use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct CodecsTab;

impl Component for CodecsTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
