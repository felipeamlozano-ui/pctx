use std::sync::Arc;

use rayon::prelude::*;
use tree_sitter::{Language, Node, Parser};

use crate::core::ast::cache::{blake3_hash, AstCache};
use crate::core::ports::{AstParser, CacheStore, RepresentationMode, SkeletonOutput, SymbolNode};
use crate::types::{PctxError, Result};

#[derive(Debug, Clone, Default)]
pub struct AstSkeletonizer;

impl AstSkeletonizer {
    pub fn new() -> Self {
        Self
    }

    pub fn language_for_ext(ext: &str) -> &'static str {
        match ext.to_ascii_lowercase().as_str() {
            "rs" => "rust",
            "py" => "python",
            "ts" => "typescript",
            "tsx" => "tsx",
            "js" | "jsx" => "javascript",
            "c" | "h" => "c",
            "cpp" | "cc" | "cxx" | "hpp" => "cpp",
            "dart" => "dart",
            _ => "text",
        }
    }

    fn ts_language(language: &str) -> Option<(Language, bool)> {
        match language.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Some((tree_sitter_rust::LANGUAGE.into(), false)),
            "python" | "py" => Some((tree_sitter_python::LANGUAGE.into(), true)),
            "typescript" | "ts" => {
                Some((tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), false))
            }
            "tsx" => Some((tree_sitter_typescript::LANGUAGE_TSX.into(), false)),
            "javascript" | "js" | "jsx" => Some((tree_sitter_javascript::LANGUAGE.into(), false)),
            "c" => Some((tree_sitter_c::LANGUAGE.into(), false)),
            "cpp" | "c++" => Some((tree_sitter_cpp::LANGUAGE.into(), false)),
            "dart" => Some((tree_sitter_dart::LANGUAGE.into(), false)),
            _ => None,
        }
    }

    pub fn skeletonize_cached(
        &self,
        language: &str,
        content: &str,
        cache: &AstCache,
    ) -> Result<Arc<SkeletonOutput>> {
        let key = (blake3_hash(content.as_bytes()), RepresentationMode::AstSkeleton);
        if let Some(hit) = cache.get(&key) {
            return Ok(hit);
        }
        let out = Arc::new(self.skeletonize(language, content)?);
        cache.insert(key, Arc::clone(&out));
        Ok(out)
    }

    pub fn skeletonize_batch(
        &self,
        items: &[(&str, &str)],
        cache: &AstCache,
    ) -> Vec<Result<Arc<SkeletonOutput>>> {
        items
            .par_iter()
            .map(|(lang, content)| self.skeletonize_cached(lang, content, cache))
            .collect()
    }
}

impl AstParser for AstSkeletonizer {
    fn parse_symbols(&self, language: &str, content: &str) -> Result<Vec<SymbolNode>> {
        let Some((ts_lang, _)) = Self::ts_language(language) else {
            return Ok(fallback_symbols(content));
        };
        let mut parser = Parser::new();
        parser
            .set_language(&ts_lang)
            .map_err(|e| PctxError::Stage(format!("tree-sitter set_language: {e}")))?;
        let tree = parser
            .parse(content, None)
            .ok_or_else(|| PctxError::Stage("tree-sitter parse returned None".to_string()))?;

        let mut symbols = Vec::new();
        collect_symbols(tree.root_node(), content.as_bytes(), &mut symbols);
        Ok(symbols)
    }

    fn skeletonize(&self, language: &str, content: &str) -> Result<SkeletonOutput> {
        let original_lines = content.lines().count();
        let Some((ts_lang, is_python)) = Self::ts_language(language) else {
            let skeleton = fallback_skeleton(content);
            let skeleton_lines = skeleton.lines().count();
            return Ok(SkeletonOutput {
                language: language.to_string(),
                skeleton,
                symbols: fallback_symbols(content),
                original_lines,
                skeleton_lines,
            });
        };

        let mut parser = Parser::new();
        parser
            .set_language(&ts_lang)
            .map_err(|e| PctxError::Stage(format!("tree-sitter set_language: {e}")))?;
        let tree = parser
            .parse(content, None)
            .ok_or_else(|| PctxError::Stage("tree-sitter parse returned None".to_string()))?;

        let src = content.as_bytes();
        let mut symbols = Vec::new();
        collect_symbols(tree.root_node(), src, &mut symbols);

        let mut body_spans: Vec<(usize, usize, usize)> = Vec::new();
        collect_body_spans(tree.root_node(), &mut body_spans);
        body_spans.sort_by_key(|&(start, _, _)| start);

        // Merge overlapping spans so nested function bodies are covered by outer ones.
        let mut merged: Vec<(usize, usize, usize)> = Vec::new();
        for span in body_spans {
            if let Some(last) = merged.last_mut() {
                if span.0 <= last.1 {
                    if span.1 > last.1 {
                        last.1 = span.1;
                        last.2 = span.2.max(last.2);
                    }
                    continue;
                }
            }
            merged.push(span);
        }

        let mut out = String::with_capacity(content.len() / 2);
        let mut cursor = 0usize;
        for (start_b, end_b, lines_count) in merged {
            if start_b > cursor && start_b <= content.len() {
                out.push_str(&content[cursor..start_b]);
            }
            if is_python {
                out.push_str(&format!("# ... {lines_count} lines"));
            } else {
                out.push_str(&format!("{{ /* ... {lines_count} lines */ }}"));
            }
            cursor = end_b.min(content.len());
        }
        if cursor < content.len() {
            out.push_str(&content[cursor..]);
        }

        let skeleton_lines = out.lines().count();
        Ok(SkeletonOutput {
            language: language.to_string(),
            skeleton: out,
            symbols,
            original_lines,
            skeleton_lines,
        })
    }
}

fn is_symbol_kind(kind: &str) -> bool {
    matches!(
        kind,
        "function_item"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "impl_item"
            | "function_definition"
            | "class_definition"
            | "function_declaration"
            | "method_definition"
            | "class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "struct_specifier"
            | "class_specifier"
            | "enum_specifier"
            | "function_signature"
    )
}

fn is_body_kind(kind: &str) -> bool {
    matches!(
        kind,
        "block"
            | "statement_block"
            | "compound_statement"
            | "function_body"
            | "class_body"
    )
}

fn collect_symbols(node: Node<'_>, src: &[u8], out: &mut Vec<SymbolNode>) {
    if is_symbol_kind(node.kind()) {
        let name = node
            .child_by_field_name("name")
            .and_then(|n| n.utf8_text(src).ok())
            .unwrap_or("<anon>")
            .to_string();
        let text = node.utf8_text(src).unwrap_or("");
        let sig = text.lines().next().unwrap_or("").trim().to_string();
        out.push(SymbolNode {
            name,
            kind: node.kind().to_string(),
            start_line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
            signature: sig,
        });
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_symbols(child, src, out);
    }
}

fn collect_body_spans(node: Node<'_>, out: &mut Vec<(usize, usize, usize)>) {
    // Only collapse bodies of functions/methods/impls, keeping struct/class/enum fields visible
    let parent_kind = node.parent().map(|p| p.kind()).unwrap_or("");
    let is_fn_parent = matches!(
        parent_kind,
        "function_item"
            | "function_definition"
            | "function_declaration"
            | "method_definition"
            | "method_declaration"
            | "arrow_function"
            | "lambda"
    );

    if is_fn_parent && is_body_kind(node.kind()) {
        let start_row = node.start_position().row;
        let end_row = node.end_position().row;
        let lines = end_row.saturating_sub(start_row).max(1);
        if lines >= 2 {
            out.push((node.start_byte(), node.end_byte(), lines));
            return;
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_body_spans(child, out);
    }
}

fn fallback_symbols(content: &str) -> Vec<SymbolNode> {
    content
        .lines()
        .enumerate()
        .filter_map(|(idx, line)| {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.starts_with("fn ") || trimmed.starts_with("def ")
            {
                Some(SymbolNode {
                    name: trimmed.chars().take(48).collect(),
                    kind: "line".to_string(),
                    start_line: idx + 1,
                    end_line: idx + 1,
                    signature: trimmed.to_string(),
                })
            } else {
                None
            }
        })
        .take(32)
        .collect()
}

fn fallback_skeleton(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() <= 20 {
        return content.to_string();
    }
    let head = lines[..10].join("\n");
    let tail = lines[lines.len() - 5..].join("\n");
    format!(
        "{head}\n/* ... {} lines omitted ... */\n{tail}",
        lines.len() - 15
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_for_ext_distinguishes_ts_and_tsx() {
        assert_eq!(AstSkeletonizer::language_for_ext("ts"), "typescript");
        assert_eq!(AstSkeletonizer::language_for_ext("tsx"), "tsx");
        assert_eq!(AstSkeletonizer::language_for_ext("jsx"), "javascript");
        assert_eq!(AstSkeletonizer::language_for_ext("cxx"), "cpp");
    }

    #[test]
    fn skeletonizes_tsx_component_using_tsx_grammar() {
        let src = r#"
interface Props {
    label: string;
}

export function Button({ label }: Props): JSX.Element {
    const handleClick = () => {
        console.log(label);
    };
    return <button onClick={handleClick}><span>{label}</span></button>;
}
"#;
        let lang = AstSkeletonizer::language_for_ext("tsx");
        let out = AstSkeletonizer::new().skeletonize(lang, src).unwrap();
        assert_eq!(out.language, "tsx");
        assert!(out.symbols.iter().any(|s| s.name == "Props"));
        assert!(out.symbols.iter().any(|s| s.name == "Button"));
        assert!(out.skeleton.contains("/* ..."));
        assert!(!out.skeleton.contains("<span>{label}</span>"));
    }

    #[test]
    fn skeletonizes_jsx_component() {
        let src = r#"
export function Greeting({ name }) {
    const msg = `Hello, ${name}`;
    const style = { color: "green" };
    return <div style={style}><p>{msg}</p></div>;
}
"#;
        let lang = AstSkeletonizer::language_for_ext("jsx");
        let out = AstSkeletonizer::new().skeletonize(lang, src).unwrap();
        assert_eq!(out.language, "javascript");
        assert!(out.symbols.iter().any(|s| s.name == "Greeting"));
        assert!(out.skeleton.contains("/* ..."));
    }
}
