use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct ReceiverTab;

impl Component for ReceiverTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
