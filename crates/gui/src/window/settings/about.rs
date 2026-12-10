use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct AboutTab;

impl Component for AboutTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
