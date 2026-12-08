use crate::ast::{MixScript, TopItem};
use crate::error::DslError;
use crate::parse_script;

/// Computes byte-range edits updating or inserting `pairs` into the script's `set { }` block.
/// If no `set { }` block exists and `pairs` is non-empty, emits an insertion at byte offset 0.
pub fn set_edits(ast: &MixScript, pairs: &[(&str, String)]) -> Vec<(usize, usize, String)> {
    if pairs.is_empty() {
        return Vec::new();
    }
    for item in &ast.items {
        if let TopItem::Set(assigns) = &item.node {
            let mut edits = Vec::new();
            let mut appended = String::new();
            for (key, value) in pairs {
                if let Some(existing) = assigns.iter().find(|a| a.key == *key) {
                    edits.push((existing.value.span.start, existing.value.span.end, value.clone()));
                } else {
                    appended.push_str(&format!("  {key} = {value}\n"));
                }
            }
            if !appended.is_empty() {
                edits.push((item.span.end - 1, item.span.end - 1, appended));
            }
            return edits;
        }
    }
    let mut block = String::from("set {\n");
    for (key, value) in pairs {
        block.push_str(&format!("  {key} = {value}\n"));
    }
    block.push_str("}\n\n");
    vec![(0, 0, block)]
}

/// Applies non-overlapping byte-range replacements from back to front so earlier offsets stay valid.
pub fn apply_byte_edits(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut out = text.to_string();
    let mut limit = usize::MAX;
    for (s, e, rep) in edits {
        if s <= e && e <= limit && e <= out.len() {
            out.replace_range(s..e, &rep);
            limit = s;
        }
    }
    out
}

/// Parses `text` and upserts all `(key, value)` pairs into the `set { }` block.
pub fn upsert(text: &str, pairs: &[(&str, String)]) -> Result<String, DslError> {
    if pairs.is_empty() {
        return Ok(text.to_string());
    }
    let ast = parse_script(text)?;
    let edits = set_edits(&ast, pairs);
    Ok(apply_byte_edits(text, edits))
}
