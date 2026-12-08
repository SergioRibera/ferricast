//! A decoded NV12 surface as DMA-BUFs, one image per plane.
//!
//! `cros-libva`'s own `export_prime` asks for composed layers only, which
//! NVIDIA's VA-API driver refuses; renderers want the planes as separate
//! images anyway, so the export is asked for both ways here.

use std::os::fd::{FromRawFd as _, OwnedFd};

use cros_libva as libva;
use ferricast_core::{DmaBufFd, DmaBufImage, DmaBufPlane};
use libva::{Display, Surface, VADRMPRIMESurfaceDescriptor};

/// DRM fourccs of the planes (`drm_fourcc.h`).
const DRM_FORMAT_R8: u32 = u32::from_le_bytes(*b"R8  ");
const DRM_FORMAT_GR88: u32 = u32::from_le_bytes(*b"GR88");
const DRM_FORMAT_RG88: u32 = u32::from_le_bytes(*b"RG88");
const DRM_FORMAT_NV12: u32 = u32::from_le_bytes(*b"NV12");

/// Why a surface was not exported.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ExportError {
    #[error("vaExportSurfaceHandle failed with status {0}")]
    Refused(i32),
    #[error("the driver exported {layers} layers ending in format {fourcc:#010x}, not NV12 planes")]
    Layout { layers: usize, fourcc: u32 },
    #[error("the export names a DMA-BUF it did not hand out")]
    Object,
}

/// One layer of an export: an image of `drm_format` in `num_planes`
/// planes, each at `offset` of the object `object_index` names.
#[derive(Debug, Clone, Copy)]
struct Layer {
    drm_format: u32,
    num_planes: u32,
    object_index: [u32; 4],
    offset: [u32; 4],
    pitch: [u32; 4],
}

/// The descriptors and layers of one `vaExportSurfaceHandle` call.
struct Exported {
    objects: Vec<(DmaBufFd, u32, u64)>,
    layers: Vec<Layer>,
}

impl Exported {
    fn new(display: &Display, surface: &Surface<()>, layers: u32) -> Result<Self, ExportError> {
        let mut descriptor = VADRMPRIMESurfaceDescriptor::default();
        // SAFETY: `display` and `surface` are live libva objects of the
        // same display, and `descriptor` is the structure
        // `VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2` makes the call fill.
        let status = unsafe {
            libva::vaExportSurfaceHandle(
                display.handle(),
                surface.id(),
                libva::VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2,
                libva::VA_EXPORT_SURFACE_READ_ONLY | layers,
                (&raw mut descriptor).cast(),
            )
        };
        if status != 0 {
            return Err(ExportError::Refused(status));
        }
        // Owned before anything can fail, so no descriptor leaks.
        let objects = descriptor
            .objects
            .iter()
            .take(descriptor.num_objects as usize)
            .map(|object| {
                // SAFETY: a successful export hands the caller one new
                // descriptor per object, owned from here on.
                let fd = unsafe { OwnedFd::from_raw_fd(object.fd) };
                (DmaBufFd::from(fd), object.size, object.drm_format_modifier)
            })
            .collect();
        let layers = descriptor
            .layers
            .iter()
            .take(descriptor.num_layers as usize)
            .map(|layer| Layer {
                drm_format: layer.drm_format,
                num_planes: layer.num_planes,
                object_index: layer.object_index,
                offset: layer.offset,
                pitch: layer.pitch,
            })
            .collect();
        Ok(Self { objects, layers })
    }

    /// Plane `plane` of layer `layer` as an image of `fourcc`.
    fn image(
        &self,
        layer: usize,
        plane: usize,
        fourcc: u32,
        (width, height): (u32, u32),
    ) -> Result<DmaBufImage, ExportError> {
        let described = self.layers.get(layer).ok_or(ExportError::Object)?;
        if plane >= described.num_planes as usize {
            return Err(ExportError::Object);
        }
        let (fd, size, modifier) = self
            .objects
            .get(described.object_index[plane] as usize)
            .ok_or(ExportError::Object)?;
        Ok(DmaBufImage {
            fourcc,
            width,
            height,
            plane: DmaBufPlane {
                fd: fd.clone(),
                offset: described.offset[plane],
                stride: described.pitch[plane],
                modifier: *modifier,
                size: *size,
            },
        })
    }

    /// The luma and chroma images of a `width` × `height` NV12 picture.
    fn nv12(&self, (width, height): (u32, u32)) -> Result<Vec<DmaBufImage>, ExportError> {
        let chroma = (width.div_ceil(2), height.div_ceil(2));
        match self.layers.as_slice() {
            [luma, chroma_layer, ..]
                if luma.drm_format == DRM_FORMAT_R8
                    && matches!(chroma_layer.drm_format, DRM_FORMAT_GR88 | DRM_FORMAT_RG88) =>
            {
                // The chroma layer keeps the name the driver gave it: an
                // importer has to hand that very format back to the
                // driver's own EGL.
                Ok(vec![
                    self.image(0, 0, DRM_FORMAT_R8, (width, height))?,
                    self.image(1, 0, chroma_layer.drm_format, chroma)?,
                ])
            }
            [both] if both.drm_format == DRM_FORMAT_NV12 && both.num_planes == 2 => Ok(vec![
                self.image(0, 0, DRM_FORMAT_R8, (width, height))?,
                self.image(0, 1, DRM_FORMAT_GR88, chroma)?,
            ]),
            layers => Err(ExportError::Layout {
                layers: layers.len(),
                fourcc: layers.last().map_or(0, |layer| layer.drm_format),
            }),
        }
    }
}

/// The planes of `surface`'s `size` picture (its top-left corner) as
/// DMA-BUF images, luma first.
///
/// # Errors
/// The driver exports no DMA-BUF for the surface, or not as NV12 planes.
pub(crate) fn nv12_images(
    display: &Display,
    surface: &Surface<()>,
    size: (u32, u32),
) -> Result<Vec<DmaBufImage>, ExportError> {
    Exported::new(display, surface, libva::VA_EXPORT_SURFACE_SEPARATE_LAYERS)
        .or_else(|_| Exported::new(display, surface, libva::VA_EXPORT_SURFACE_COMPOSED_LAYERS))?
        .nv12(size)
}
