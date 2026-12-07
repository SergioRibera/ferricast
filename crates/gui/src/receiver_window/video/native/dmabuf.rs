//! VA-API pictures (the DMA-BUF planes of the decoder's surfaces) as
//! textures of an OpenGL renderer running on EGL.
//!
//! Each plane is imported as an image of its own (`R8` luma, `GR88`
//! chroma) and attached to a texture, so the renderer samples the very
//! memory the decoder wrote. A decoder cycles through a small pool of
//! surfaces whose memory does not move, so the textures are kept per
//! surface and a picture usually costs no import at all.

mod egl;

use std::os::fd::RawFd;

use ferricast::{DmaBufFd, DmaBufImage, DmaBufSurface, NativeFrame, PixelFormat, SurfaceKind};
use skia_safe::gpu::{
    self, BackendAPI, BackendTexture, DirectContextId, RecordingContext, SurfaceOrigin,
    YUVABackendTextures,
};
use skia_safe::{ISize, Image};

pub(super) use self::egl::EglError;
use self::egl::{Egl, PlaneTexture};
use super::ImportError;
use crate::receiver_window::video::Layout;

/// DRM fourccs of the planes (`drm_fourcc.h`) and the sized OpenGL
/// formats that read them the same way. Mesa's drivers call the chroma
/// plane `GR88`; NVIDIA's calls it `RG88` and its EGL still puts Cb in
/// the red channel, as drawing its pictures next to their readback shows.
const DRM_FORMAT_R8: u32 = u32::from_le_bytes(*b"R8  ");
const DRM_FORMAT_GR88: u32 = u32::from_le_bytes(*b"GR88");
const DRM_FORMAT_RG88: u32 = u32::from_le_bytes(*b"RG88");
const GL_R8: u32 = 0x8229;
const GL_RG8: u32 = 0x822B;

/// Imports after which the textures of a surface no picture came in are
/// freed: the decoder dropped its pool (the stream changed), and the
/// images that sampled them are long gone.
const IDLE_IMPORTS: u64 = 120;

/// Samples one window's VA-API pictures in place.
#[derive(Default)]
pub(super) struct DmaBufImporter {
    /// The renderer's context, found on the first import.
    egl: Option<Egl>,
    renderer: Option<DirectContextId>,
    surfaces: Vec<Imported>,
    imports: u64,
}

/// Which memory a pair of plane textures samples.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    /// Descriptor and offset of each plane. The descriptors are held in
    /// [`Imported`], so their numbers name the same memory for as long
    /// as the key is around.
    planes: [(RawFd, u32); 2],
    size: ISize,
}

/// The textures of one decoder surface.
struct Imported {
    key: Key,
    _memory: [DmaBufFd; 2],
    textures: [PlaneTexture; 2],
    backend: [BackendTexture; 2],
    /// The import that last used it.
    used: u64,
}

impl DmaBufImporter {
    /// `frame`'s picture as an image of `context`, sampling its planes.
    pub(super) fn import(
        &mut self,
        context: &mut RecordingContext,
        frame: &NativeFrame,
    ) -> Result<Image, ImportError> {
        let surface = frame
            .surface::<DmaBufSurface>()
            .ok_or(ImportError::Surface {
                kind: SurfaceKind::DmaBuf,
                backend: BackendAPI::OpenGL,
            })?;
        let format = frame.format();
        let [luma, chroma] = surface.images() else {
            return Err(ImportError::Format(format));
        };
        if format != PixelFormat::Nv12
            || luma.fourcc != DRM_FORMAT_R8
            || ![DRM_FORMAT_GR88, DRM_FORMAT_RG88].contains(&chroma.fourcc)
        {
            return Err(ImportError::Format(format));
        }
        let planar = Layout::of(format, frame.colour, frame.height)
            .and_then(|layout| layout.planar(frame.height))
            .ok_or(ImportError::Format(format))?;
        let size = ISize::new(
            i32::try_from(frame.width).unwrap_or(0),
            i32::try_from(frame.height).unwrap_or(0),
        );
        let info = planar
            .info(size)
            .ok_or(ImportError::Renderer("YCbCr description"))?;
        let sizes = <[ISize; 2]>::try_from(info.plane_dimensions())
            .map_err(|_| ImportError::Renderer("two-plane picture"))?;

        let mut direct = context
            .as_direct_context()
            .ok_or(ImportError::NoGpuContext)?;
        if self.renderer != Some(direct.id())
            || self.egl.as_ref().is_some_and(|egl| !egl.is_current())
        {
            // Another context: the textures made so far are not its own.
            self.clear();
            self.egl = Some(Egl::current()?);
            self.renderer = Some(direct.id());
        }
        let egl = self.egl.as_ref().ok_or(EglError::NotCurrent)?;

        self.imports += 1;
        let now = self.imports;
        let key = Key {
            planes: [luma, chroma].map(|image| (image.plane.fd.as_raw_fd(), image.plane.offset)),
            size,
        };
        let known = self.surfaces.iter().position(|known| known.key == key);
        let index = if let Some(index) = known {
            index
        } else {
            let imported = Imported::new(egl, key, [luma, chroma], sizes)?;
            // The textures were bound behind the renderer's back.
            direct.reset_gl_texture_bindings();
            self.surfaces.push(imported);
            self.surfaces.len() - 1
        };
        self.surfaces[index].used = now;
        let textures =
            YUVABackendTextures::new(&info, &self.surfaces[index].backend, SurfaceOrigin::TopLeft)
                .ok_or(ImportError::Renderer("YCbCr texture set"))?;
        let image =
            gpu::images::texture_from_yuva_textures(context, &textures, planar.image_space.clone())
                .ok_or(ImportError::Renderer("YCbCr image"))?;
        self.retire_idle(now);
        planar
            .managed(context, image)
            .ok_or(ImportError::Renderer("sRGB image"))
    }

    /// Frees the textures of surfaces no picture came in for a while.
    fn retire_idle(&mut self, now: u64) {
        let Some(egl) = self.egl.as_ref() else { return };
        let (kept, idle): (Vec<_>, Vec<_>) = std::mem::take(&mut self.surfaces)
            .into_iter()
            .partition(|known| now - known.used <= IDLE_IMPORTS);
        self.surfaces = kept;
        for surface in idle {
            surface.free(egl);
        }
    }

    fn clear(&mut self) {
        let surfaces = std::mem::take(&mut self.surfaces);
        if let Some(egl) = self.egl.take() {
            for surface in surfaces {
                surface.free(&egl);
            }
        }
        self.renderer = None;
    }
}

impl Drop for DmaBufImporter {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Imported {
    fn new(
        egl: &Egl,
        key: Key,
        [luma, chroma]: [&DmaBufImage; 2],
        sizes: [ISize; 2],
    ) -> Result<Self, EglError> {
        let luma_texture = egl.texture(luma)?;
        let chroma_texture = match egl.texture(chroma) {
            Ok(texture) => texture,
            Err(error) => {
                egl.delete(&luma_texture);
                return Err(error);
            }
        };
        let backend = [
            luma_texture.backend((sizes[0].width, sizes[0].height), GL_R8),
            chroma_texture.backend((sizes[1].width, sizes[1].height), GL_RG8),
        ];
        Ok(Self {
            key,
            _memory: [luma.plane.fd.clone(), chroma.plane.fd.clone()],
            textures: [luma_texture, chroma_texture],
            backend,
            used: 0,
        })
    }

    fn free(self, egl: &Egl) {
        for texture in &self.textures {
            egl.delete(texture);
        }
    }
}
