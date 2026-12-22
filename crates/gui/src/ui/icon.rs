use freya::icons::lucide;
use freya::prelude::*;

use crate::theme::Rgb;

/// The Lucide glyphs the screens use, drawn as SVG instead of text so
/// they look the same whatever fonts the system has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Activity,
    Cast,
    Check,
    Close,
    ExternalLink,
    Minus,
    More,
    Plus,
    Protocols,
    Settings,
}

impl Icon {
    fn source(self) -> (&'static str, bytes::Bytes) {
        match self {
            Self::Activity => ("lucide-activity", lucide::activity()),
            Self::Cast => ("lucide-cast", lucide::cast()),
            Self::Check => ("lucide-check", lucide::check()),
            Self::Close => ("lucide-x", lucide::x()),
            Self::ExternalLink => ("lucide-external-link", lucide::external_link()),
            Self::Minus => ("lucide-minus", lucide::minus()),
            Self::More => ("lucide-ellipsis", lucide::ellipsis()),
            Self::Plus => ("lucide-plus", lucide::plus()),
            Self::Protocols => ("lucide-radio-tower", lucide::radio_tower()),
            Self::Settings => ("lucide-settings", lucide::settings()),
        }
    }
}

/// `icon` as a `size` px square stroked in `color`.
pub fn icon(icon: Icon, size: f32, color: Rgb) -> SvgViewer {
    SvgViewer::new(icon.source())
        .show_loader(false)
        .color(Color::from(color))
        .width(Size::px(size))
        .height(Size::px(size))
}
