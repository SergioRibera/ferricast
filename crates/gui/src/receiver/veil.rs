//! The soft dark veil drawn behind a block of text over a photo: full
//! strength over the text, fading out around it, as dark as the picture
//! under that text needs (see [`crate::gallery::luma`]).

use std::rc::Rc;

use freya::prelude::*;
use skia_safe::RuntimeEffect;

use crate::gallery::luma::{Bounds, LumaMap, scrim_alpha};
use crate::theme::Rgb;

/// Full alpha over the middle of the text, easing out from inside its
/// box to nothing `feather` pixels past it, so no edge of the box shows
/// and it reads as a shadow rather than a panel. Premultiplied black.
const SKSL: &str = "
uniform float2 origin;
uniform float2 size;
uniform float feather;
uniform float alpha;
half4 main(float2 p) {
    float2 center = origin + size * 0.5;
    float2 inner = size * 0.5 - feather;
    float2 q = abs(p - center) - inner;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0);
    float inset = feather * 0.5;
    float t = clamp((d + inset) / (feather + inset), 0.0, 1.0);
    float a = alpha * (1.0 - smoothstep(0.0, 1.0, t));
    return half4(0.0, 0.0, 0.0, a);
}
";

thread_local! {
    static EFFECT: Option<Rc<RuntimeEffect>> = RuntimeEffect::make_for_shader(SKSL, None)
        .inspect_err(|e| tracing::warn!("text veil shader: {e}"))
        .ok()
        .map(Rc::new);
}

/// How far the veil reaches past the text, in screen pixels.
#[must_use]
pub fn feather(text_height: f32) -> f32 {
    (text_height * 1.2).max(48.)
}

/// The veil a block of text needs over the pictures on screen: `front`
/// fading in at `opacity` over `back`. `text` is the dimmest text
/// colour of the block.
#[must_use]
pub fn needed(
    bounds: Bounds,
    window: (f32, f32),
    text: Rgb,
    front: Option<&LumaMap>,
    back: Option<&LumaMap>,
    opacity: f32,
) -> f32 {
    let Rgb(r, g, b) = text;
    let text = crate::gallery::luma::relative_luminance(r, g, b);
    let alpha =
        |map: Option<&LumaMap>| map.map_or(0., |map| scrim_alpha(map.peak(bounds, window), text));
    let front = alpha(front);
    match back {
        Some(_) => alpha(back) * (1. - opacity) + front * opacity,
        None => front * opacity,
    }
}

/// The veil behind a `width × height` block, as a child placed first in
/// the block so the text paints over it.
#[must_use]
pub fn veil(width: f32, height: f32, alpha: f32) -> Rect {
    let reach = feather(height);
    let (w, h) = (width + 2. * reach, height + 2. * reach);
    let shell = rect()
        .position(Position::new_absolute().top(-reach).left(-reach))
        .width(Size::px(w))
        .height(Size::px(h));
    if alpha <= 0.001 {
        return shell;
    }
    let Some(effect) = EFFECT.with(Clone::clone) else {
        return shell;
    };
    let fill = ShaderFill::new(
        SKSL,
        (*effect).clone(),
        move |effect: &RuntimeEffect, area: Area| {
            let uniforms = super::shader::uniforms(
                effect,
                &[
                    ("origin", &[area.min_x(), area.min_y()]),
                    ("size", &[area.width(), area.height()]),
                    ("feather", &[reach]),
                    ("alpha", &[alpha]),
                ],
            );
            effect.make_shader(uniforms, &[], None)
        },
    );
    shell.background(fill)
}
