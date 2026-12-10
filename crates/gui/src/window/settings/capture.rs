use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct CaptureTab;

impl Component for CaptureTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
