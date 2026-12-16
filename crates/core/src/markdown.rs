//! Markdown reading-mode parser and offset-accurate task checkbox toggler
//! powered by `pulldown-cmark` (`>= 0.13.6`, zero Windows API dependencies).

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Inline text styling for a span inside a Markdown block.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strikethrough: bool,
    pub link_url: Option<String>,
}

/// A styled text fragment inside a heading, paragraph, list item, or quote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub text: String,
    pub style: InlineStyle,
}

impl InlineSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: InlineStyle::default(),
        }
    }
}

/// Kind of list item marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListItemKind {
    /// Unordered bullet (`-`, `*`, `+`).
    Bullet,
    /// Ordered list item (`1.`, `2.`, ...).
    Ordered(u64),
    /// Interactive task checkbox (`- [ ]` / `- [x]`) with 0-based `task_index` in the document.
    Task { task_index: usize, checked: bool },
}

/// Block-level element in a parsed reading-mode Markdown document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
    },
    Paragraph {
        spans: Vec<InlineSpan>,
    },
    ListItem {
        depth: u8,
        kind: ListItemKind,
        spans: Vec<InlineSpan>,
    },
    BlockQuote {
        spans: Vec<InlineSpan>,
    },
    CodeBlock {
        code: String,
    },
    Rule,
}

/// Summary counts of task checkboxes in a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TaskStats {
    pub completed: usize,
    pub total: usize,
}

/// Parsed reading-mode representation of a Markdown note.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MarkdownDocument {
    pub blocks: Vec<MarkdownBlock>,
    pub tasks: TaskStats,
}

fn parser_options() -> Options {
    Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH
}

/// Parse Markdown source into structured reading-mode blocks and inline spans.
pub fn parse_markdown(source: &str) -> MarkdownDocument {
    let parser = Parser::new_ext(source, parser_options());

    let mut blocks: Vec<MarkdownBlock> = Vec::new();
    let mut tasks = TaskStats::default();

    // Active inline style stack
    let mut bold_depth: usize = 0;
    let mut italic_depth: usize = 0;
    let mut strike_depth: usize = 0;
    let mut link_stack: Vec<String> = Vec::new();

    // Active block containers
    let mut list_stack: Vec<Option<u64>> = Vec::new(); // None = bullet, Some(next_num)
    let mut quote_depth: usize = 0;
    let mut in_heading: Option<u8> = None;
    let mut in_code_block = false;
    let mut code_buf = String::new();
    let mut current_spans: Vec<InlineSpan> = Vec::new();

    // Active list item state (supports nested lists by flushing item text before nested list)
    struct ActiveItem {
        depth: u8,
        kind: ListItemKind,
        emitted: bool,
    }
    let mut item_stack: Vec<ActiveItem> = Vec::new();

    let flush_current_item = |item_stack: &mut Vec<ActiveItem>,
                              current_spans: &mut Vec<InlineSpan>,
                              blocks: &mut Vec<MarkdownBlock>| {
        if let Some(top) = item_stack.last_mut()
            && (!top.emitted || !current_spans.is_empty())
        {
            let spans = std::mem::take(current_spans);
            if !top.emitted {
                top.emitted = true;
                blocks.push(MarkdownBlock::ListItem {
                    depth: top.depth,
                    kind: top.kind.clone(),
                    spans,
                });
            } else if !spans.is_empty() {
                blocks.push(MarkdownBlock::Paragraph { spans });
            }
        }
    };

    let current_style = |bold: usize, italic: usize, strike: usize, links: &[String]| InlineStyle {
        bold: bold > 0,
        italic: italic > 0,
        code: false,
        strikethrough: strike > 0,
        link_url: links.last().cloned(),
    };

    let push_span = |spans: &mut Vec<InlineSpan>, text: &str, style: InlineStyle| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = spans.last_mut()
            && last.style == style
        {
            last.text.push_str(text);
            return;
        }
        spans.push(InlineSpan {
            text: text.to_string(),
            style,
        });
    };

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let lvl = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                in_heading = Some(lvl);
                current_spans.clear();
            }
            Event::End(TagEnd::Heading(_)) => {
                let level = in_heading.take().unwrap_or(1);
                let spans = std::mem::take(&mut current_spans);
                blocks.push(MarkdownBlock::Heading { level, spans });
            }
            Event::Start(Tag::Paragraph) => {
                if item_stack.is_empty() {
                    current_spans.clear();
                } else if !current_spans.is_empty() {
                    // Separate multiple paragraphs inside a list item cleanly
                    flush_current_item(&mut item_stack, &mut current_spans, &mut blocks);
                }
            }
            Event::End(TagEnd::Paragraph) => {
                if !item_stack.is_empty() {
                    flush_current_item(&mut item_stack, &mut current_spans, &mut blocks);
                } else if quote_depth > 0 {
                    let spans = std::mem::take(&mut current_spans);
                    if !spans.is_empty() {
                        blocks.push(MarkdownBlock::BlockQuote { spans });
                    }
                } else {
                    let spans = std::mem::take(&mut current_spans);
                    if !spans.is_empty() {
                        blocks.push(MarkdownBlock::Paragraph { spans });
                    }
                }
            }
            Event::Start(Tag::List(first_num)) => {
                // If starting a nested list inside an item, emit the parent item first.
                flush_current_item(&mut item_stack, &mut current_spans, &mut blocks);
                list_stack.push(first_num);
            }
            Event::End(TagEnd::List(_)) => {
                list_stack.pop();
            }
            Event::Start(Tag::Item) => {
                let depth = list_stack.len().saturating_sub(1) as u8;
                let kind = match list_stack.last_mut() {
                    Some(Some(num)) => {
                        let n = *num;
                        *num = num.saturating_add(1);
                        ListItemKind::Ordered(n)
                    }
                    _ => ListItemKind::Bullet,
                };
                current_spans.clear();
                item_stack.push(ActiveItem {
                    depth,
                    kind,
                    emitted: false,
                });
            }
            Event::End(TagEnd::Item) => {
                flush_current_item(&mut item_stack, &mut current_spans, &mut blocks);
                item_stack.pop();
            }
            Event::TaskListMarker(checked) => {
                let task_index = tasks.total;
                tasks.total += 1;
                if checked {
                    tasks.completed += 1;
                }
                if let Some(top) = item_stack.last_mut() {
                    top.kind = ListItemKind::Task {
                        task_index,
                        checked,
                    };
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                quote_depth += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                if !current_spans.is_empty() {
                    let spans = std::mem::take(&mut current_spans);
                    blocks.push(MarkdownBlock::BlockQuote { spans });
                }
                quote_depth = quote_depth.saturating_sub(1);
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flush_current_item(&mut item_stack, &mut current_spans, &mut blocks);
                in_code_block = true;
                code_buf.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                let code = std::mem::take(&mut code_buf);
                blocks.push(MarkdownBlock::CodeBlock {
                    code: code.trim_end_matches('\n').to_string(),
                });
            }
            Event::Start(Tag::Strong) => bold_depth += 1,
            Event::End(TagEnd::Strong) => bold_depth = bold_depth.saturating_sub(1),
            Event::Start(Tag::Emphasis) => italic_depth += 1,
            Event::End(TagEnd::Emphasis) => italic_depth = italic_depth.saturating_sub(1),
            Event::Start(Tag::Strikethrough) => strike_depth += 1,
            Event::End(TagEnd::Strikethrough) => strike_depth = strike_depth.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. }) => {
                link_stack.push(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => {
                link_stack.pop();
            }
            Event::Text(text) => {
                if in_code_block {
                    code_buf.push_str(&text);
                } else {
                    let style = current_style(bold_depth, italic_depth, strike_depth, &link_stack);
                    push_span(&mut current_spans, &text, style);
                }
            }
            Event::Code(code) => {
                let mut style = current_style(bold_depth, italic_depth, strike_depth, &link_stack);
                style.code = true;
                push_span(&mut current_spans, &code, style);
            }
            Event::SoftBreak => {
                if in_code_block {
                    code_buf.push('\n');
                } else {
                    let style = current_style(bold_depth, italic_depth, strike_depth, &link_stack);
                    push_span(&mut current_spans, "\n", style);
                }
            }
            Event::HardBreak => {
                if in_code_block {
                    code_buf.push('\n');
                } else {
                    let style = current_style(bold_depth, italic_depth, strike_depth, &link_stack);
                    push_span(&mut current_spans, "\n", style);
                }
            }
            Event::Rule => {
                flush_current_item(&mut item_stack, &mut current_spans, &mut blocks);
                blocks.push(MarkdownBlock::Rule);
            }
            _ => {}
        }
    }

    if !current_spans.is_empty() {
        blocks.push(MarkdownBlock::Paragraph {
            spans: current_spans,
        });
    }

    MarkdownDocument { blocks, tasks }
}

/// Count completed and total task checkboxes in a Markdown source string.
pub fn task_stats(source: &str) -> TaskStats {
    let mut stats = TaskStats::default();
    for event in Parser::new_ext(source, parser_options()) {
        if let Event::TaskListMarker(checked) = event {
            stats.total += 1;
            if checked {
                stats.completed += 1;
            }
        }
    }
    stats
}

/// Toggle the `task_index`-th Markdown task checkbox (`- [ ]` <-> `- [x]`) in `source`,
/// using `pulldown-cmark`'s exact byte-offset iterator so code blocks and inline code
/// containing `[ ]` are never falsely touched.
///
/// Returns `Some(updated_source)` on success, or `None` if `task_index` is out of bounds.
pub fn toggle_task_checkbox(source: &str, task_index: usize) -> Option<String> {
    let mut current_idx = 0usize;
    for (event, range) in Parser::new_ext(source, parser_options()).into_offset_iter() {
        if let Event::TaskListMarker(checked) = event {
            if current_idx == task_index {
                let slice = source.get(range.clone())?;
                // pulldown-cmark's TaskListMarker byte range covers `[ ]`, `[x]`, or `[X]`.
                let replacement = if checked { "[ ]" } else { "[x]" };
                if slice.len() == 3 && slice.starts_with('[') && slice.ends_with(']') {
                    let mut out = String::with_capacity(source.len());
                    out.push_str(&source[..range.start]);
                    out.push_str(replacement);
                    out.push_str(&source[range.end..]);
                    return Some(out);
                }
                // Defensive fallback if range includes surrounding whitespace/marker
                let open = slice.find('[')?;
                let close = slice[open..].find(']')? + open;
                let abs_start = range.start + open;
                let abs_end = range.start + close + 1;
                let mut out = String::with_capacity(source.len());
                out.push_str(&source[..abs_start]);
                out.push_str(replacement);
                out.push_str(&source[abs_end..]);
                return Some(out);
            }
            current_idx += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_lists_inline_styles_links_and_tasks() {
        let md = "\
# 周五发布清单

请检查 **加粗**、*斜体*、`cargo test` 与 [Postnote 仓库](https://example.com/postnote)。

- [ ] 校验 `notes.md` 原子写入
- [x] 完成 **Markdown** 阅读态
  - [ ] 嵌套子任务
- 普通列表项

1. 第一步
2. 第二步
";
        let doc = parse_markdown(md);
        assert_eq!(
            doc.tasks,
            TaskStats {
                completed: 1,
                total: 3
            }
        );

        // Heading
        assert!(matches!(
            &doc.blocks[0],
            MarkdownBlock::Heading { level: 1, spans }
                if spans.len() == 1 && spans[0].text == "周五发布清单"
        ));

        // Paragraph inline styles
        let MarkdownBlock::Paragraph { spans } = &doc.blocks[1] else {
            panic!("expected paragraph");
        };
        assert!(spans.iter().any(|s| s.text == "加粗" && s.style.bold));
        assert!(spans.iter().any(|s| s.text == "斜体" && s.style.italic));
        assert!(spans.iter().any(|s| s.text == "cargo test" && s.style.code));
        assert!(spans.iter().any(|s| {
            s.text == "Postnote 仓库"
                && s.style.link_url.as_deref() == Some("https://example.com/postnote")
        }));

        // Task items + nested task + bullet + ordered
        let task_items: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                MarkdownBlock::ListItem { depth, kind, .. } => Some((*depth, kind.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            task_items,
            vec![
                (
                    0,
                    ListItemKind::Task {
                        task_index: 0,
                        checked: false
                    }
                ),
                (
                    0,
                    ListItemKind::Task {
                        task_index: 1,
                        checked: true
                    }
                ),
                (
                    1,
                    ListItemKind::Task {
                        task_index: 2,
                        checked: false
                    }
                ),
                (0, ListItemKind::Bullet),
                (0, ListItemKind::Ordered(1)),
                (0, ListItemKind::Ordered(2)),
            ]
        );
    }

    #[test]
    fn toggles_checkbox_by_index_and_ignores_code_blocks_and_inline_code() {
        let md = "\
# 任务清单
```md
- [ ] 代码块里的假任务不应被算入索引
```
行内 `- [ ]` 也不应被修改。

- [ ] 第一项（中文）
- [X] 第二项大写 X
  - [ ] 第三项缩进
";
        assert_eq!(
            task_stats(md),
            TaskStats {
                completed: 1,
                total: 3
            }
        );

        // Toggle index 0: [ ] -> [x]
        let t0 = toggle_task_checkbox(md, 0).expect("task 0");
        assert!(t0.contains("- [ ] 代码块里的假任务不应被算入索引"));
        assert!(t0.contains("行内 `- [ ]` 也不应被修改。"));
        assert!(t0.contains("- [x] 第一项（中文）"));
        assert!(t0.contains("- [X] 第二项大写 X"));

        // Toggle index 1: [X] -> [ ]
        let t1 = toggle_task_checkbox(&t0, 1).expect("task 1");
        assert!(t1.contains("- [ ] 第二项大写 X"));

        // Toggle index 2: nested [ ] -> [x]
        let t2 = toggle_task_checkbox(&t1, 2).expect("task 2");
        assert!(t2.contains("  - [x] 第三项缩进"));
        assert_eq!(
            task_stats(&t2),
            TaskStats {
                completed: 2,
                total: 3
            }
        );

        // Out-of-bounds returns None
        assert!(toggle_task_checkbox(&t2, 3).is_none());
    }

    #[test]
    fn toggles_checkbox_with_crlf_line_endings() {
        let md = "- [ ] Alpha\r\n- [x] Beta\r\n";
        let updated = toggle_task_checkbox(md, 0).unwrap();
        assert_eq!(updated, "- [x] Alpha\r\n- [x] Beta\r\n");
        let reverted = toggle_task_checkbox(&updated, 1).unwrap();
        assert_eq!(reverted, "- [x] Alpha\r\n- [ ] Beta\r\n");
    }
}
