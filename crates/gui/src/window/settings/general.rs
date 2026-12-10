use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct GeneralTab;

impl Component for GeneralTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
