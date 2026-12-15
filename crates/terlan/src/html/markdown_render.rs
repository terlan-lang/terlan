//! Anchored Markdown headings that accept focus during fragment navigation.

use std::cell::Cell;
use std::fmt::{self, Write};

use comrak::html::{format_document_with_formatter, format_node_default};
use comrak::nodes::NodeValue;
use comrak::options::Plugins;
use comrak::{parse_document, Arena, Options};

/// Let Comrak manage both halves of each heading, including its anchor state.
pub(super) fn render(source: &str) -> String {
    let mut options = Options::default();
    options.extension.header_id_prefix = Some(String::new());
    options.extension.header_id_prefix_in_href = true;
    let arena = Arena::new();
    let document = parse_document(&arena, source, &options);
    let opening_heading = Cell::new(false);
    let mut output = HtmlOutput {
        html: String::new(),
        opening_heading: &opening_heading,
    };
    format_document_with_formatter(
        document,
        &options,
        &mut output,
        &Plugins::default(),
        |context, node, entering| {
            let heading = entering && matches!(node.data().value, NodeValue::Heading(_));
            context.user.set(heading);
            let result = format_node_default(context, node, entering);
            context.user.set(false);
            result
        },
        &opening_heading,
    )
    .expect("formatting Markdown into a String cannot fail");
    output.html
}

/// Only the opening tag passes through this writer with the flag set.
/// Heading contents, escaped text and anchor links pass through unchanged.
struct HtmlOutput<'a> {
    html: String,
    opening_heading: &'a Cell<bool>,
}

impl Write for HtmlOutput<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.opening_heading.get() {
            if let Some(tag) = text.strip_suffix('>') {
                self.html.push_str(tag);
                self.html.push_str(" tabindex=\"-1\">");
                return Ok(());
            }
        }
        self.html.push_str(text);
        Ok(())
    }
}
