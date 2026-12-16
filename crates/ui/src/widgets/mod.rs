//! Self-drawn Direct2D + DirectWrite widget library (`postnote-ui`).

pub mod button;
pub mod input;
pub mod list;
pub mod markdown_view;
pub mod scroll_view;
pub mod switch;
pub mod tabs;

pub use button::{Button, ButtonVariant};
pub use input::TextInput;
pub use list::{ListEvent, ListItem, ListView};
pub use markdown_view::{MarkdownEvent, MarkdownView};
pub use scroll_view::ScrollView;
pub use switch::Switch;
pub use tabs::{PanelTab, TabAction, TabBar};

/// Shared interaction state across clickable self-drawn controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetState {
    Normal,
    Hovered,
    Pressed,
    Disabled,
}
