use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct GpuTab;

impl Component for GpuTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
