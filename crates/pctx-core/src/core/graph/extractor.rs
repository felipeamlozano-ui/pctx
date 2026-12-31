use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tree_sitter::{Language, Node, Parser};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolDef {
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub container: Option<String>,
    pub visibility: String,
    pub line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRef {
    pub raw: String,
    pub module_path: String,
    pub imported_names: Vec<String>,
    pub alias: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallSite {
    pub callee: String,
    pub receiver: Option<String>,
    pub enclosing: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileGraphData {
    pub path: String,
    pub lang: String,
    pub blake3_hash: [u8; 32],
    pub definitions: Vec<SymbolDef>,
    pub imports: Vec<ImportRef>,
    pub calls: Vec<CallSite>,
    pub references: HashSet<String>,
}

pub fn is_supported_code_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some(
            "rs" | "py"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "dart"
                | "c"
                | "h"
                | "cpp"
                | "cc"
                | "cxx"
                | "hpp"
        )
    )
}

fn lang_name_for_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "rs" => "rust",
        "py" => "python",
        "js" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "dart" => "dart",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        _ => "unknown",
    }
}

fn language_for_path(path: &str) -> Option<Language> {
    let ext = Path::new(path).extension().and_then(|e| e.to_str())?;
    match ext {
        "rs" => Some(tree_sitter_rust::LANGUAGE.into()),
        "py" => Some(tree_sitter_python::LANGUAGE.into()),
        "js" | "jsx" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "ts" => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "tsx" => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
        "dart" => Some(tree_sitter_dart::LANGUAGE.into()),
        "c" | "h" => Some(tree_sitter_c::LANGUAGE.into()),
        "cpp" | "cc" | "cxx" | "hpp" => Some(tree_sitter_cpp::LANGUAGE.into()),
        _ => None,
    }
}

pub fn extract_file_graph(path: &str, blake3_hash: [u8; 32], content: &str) -> FileGraphData {
    let lang_name = lang_name_for_path(path).to_string();
    let mut data = FileGraphData {
        path: path.to_string(),
        lang: lang_name.clone(),
        blake3_hash,
        definitions: Vec::new(),
        imports: Vec::new(),
        calls: Vec::new(),
        references: HashSet::new(),
    };

    let Some(lang) = language_for_path(path) else {
        return data;
    };

    let mut parser = Parser::new();
    if parser.set_language(&lang).is_err() {
        return data;
    }
    let Some(tree) = parser.parse(content, None) else {
        return data;
    };

    let src = content.as_bytes();
    let mut container_stack: Vec<String> = Vec::new();
    let mut enclosing_stack: Vec<String> = Vec::new();
    walk_node(
        tree.root_node(),
        src,
        &lang_name,
        &mut container_stack,
        &mut enclosing_stack,
        &mut data,
    );
    data
}

fn node_text<'a>(node: Node<'a>, src: &'a [u8]) -> &'a str {
    node.utf8_text(src).unwrap_or("")
}

fn is_common_builtin_or_keyword(name: &str) -> bool {
    matches!(
        name,
        "self"
            | "Self"
            | "super"
            | "crate"
            | "this"
            | "cls"
            | "true"
            | "false"
            | "null"
            | "None"
            | "True"
            | "False"
            | "undefined"
            | "Some"
            | "Ok"
            | "Err"
            | "Vec"
            | "String"
            | "str"
            | "Option"
            | "Result"
            | "Box"
            | "Arc"
            | "Rc"
            | "HashMap"
            | "HashSet"
            | "BTreeMap"
            | "BTreeSet"
            | "println"
            | "eprintln"
            | "format"
            | "write"
            | "writeln"
            | "panic"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "dbg"
            | "vec"
            | "todo"
            | "unimplemented"
            | "unreachable"
            | "print"
            | "len"
            | "range"
            | "list"
            | "dict"
            | "set"
            | "tuple"
            | "int"
            | "float"
            | "bool"
            | "bytes"
            | "isinstance"
            | "getattr"
            | "setattr"
            | "hasattr"
            | "log"
            | "warn"
            | "error"
            | "info"
            | "debug"
            | "to_string"
            | "to_owned"
            | "clone"
            | "default"
            | "from"
            | "into"
            | "unwrap"
            | "expect"
            | "as_str"
            | "as_ref"
            | "as_bytes"
            | "is_empty"
            | "is_some"
            | "is_none"
            | "is_ok"
            | "is_err"
            | "iter"
            | "into_iter"
            | "collect"
            | "map"
            | "filter"
            | "find"
            | "any"
            | "all"
            | "push"
            | "pop"
            | "get"
            | "insert"
            | "remove"
            | "contains"
            | "entry"
            | "or_default"
            | "or_insert"
            | "trim"
            | "split"
            | "join"
            | "replace"
            | "starts_with"
            | "ends_with"
            | "require"
            | "console"
            | "Promise"
            | "Array"
            | "Object"
            | "JSON"
            | "Math"
            | "Error"
            | "Date"
            | "RegExp"
            | "Number"
            | "Boolean"
            | "printf"
            | "fprintf"
            | "sprintf"
            | "malloc"
            | "calloc"
            | "realloc"
            | "free"
            | "memcpy"
            | "memset"
            | "strlen"
            | "strcmp"
    )
}

fn sep_for_lang(lang: &str) -> &'static str {
    match lang {
        "rust" | "cpp" => "::",
        _ => ".",
    }
}

fn extract_visibility(node: Node<'_>, src: &[u8], lang: &str, name: &str) -> String {
    let text = node_text(node, src).trim_start();
    match lang {
        "rust" => {
            if text.starts_with("pub(crate)") {
                "pub(crate)".to_string()
            } else if text.starts_with("pub(super)") {
                "pub(super)".to_string()
            } else if text.starts_with("pub ") || text.starts_with("pub(") {
                "pub".to_string()
            } else {
                "private".to_string()
            }
        }
        "python" | "dart" => {
            if name.starts_with('_') {
                "private".to_string()
            } else {
                "public".to_string()
            }
        }
        "javascript" | "typescript" => {
            if let Some(parent) = node.parent() {
                if parent.kind() == "export_statement" {
                    return "export".to_string();
                }
            }
            if text.starts_with("export ") {
                "export".to_string()
            } else if text.starts_with("private ") {
                "private".to_string()
            } else if text.starts_with("protected ") {
                "protected".to_string()
            } else {
                "internal".to_string()
            }
        }
        "c" | "cpp" => {
            if text.starts_with("static ") {
                "private".to_string()
            } else {
                "public".to_string()
            }
        }
        _ => "unknown".to_string(),
    }
}

fn extract_impl_target(node: Node<'_>, src: &[u8]) -> Option<String> {
    if let Some(ty) = node.child_by_field_name("type") {
        let raw = node_text(ty, src).trim();
        let cleaned = raw
            .split('<')
            .next()
            .unwrap_or(raw)
            .split("::")
            .last()
            .unwrap_or(raw)
            .trim();
        if !cleaned.is_empty() && cleaned.len() <= 80 {
            return Some(cleaned.to_string());
        }
    }
    None
}

fn walk_node(
    node: Node<'_>,
    src: &[u8],
    lang: &str,
    container_stack: &mut Vec<String>,
    enclosing_stack: &mut Vec<String>,
    out: &mut FileGraphData,
) {
    let kind = node.kind();
    let mut pushed_container = false;
    let mut pushed_enclosing = false;

    match kind {
        // Container scopes (Rust impl, C++ namespace)
        "impl_item" => {
            if let Some(target) = extract_impl_target(node, src) {
                container_stack.push(target);
                pushed_container = true;
            }
        }
        "namespace_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = node_text(name_node, src).trim();
                if !name.is_empty() && name.len() <= 80 {
                    container_stack.push(name.to_string());
                    pushed_container = true;
                }
            }
        }
        // Type definitions (also act as containers for their members)
        "struct_item"
        | "enum_item"
        | "trait_item"
        | "class_declaration"
        | "class_definition"
        | "interface_declaration"
        | "type_alias_declaration"
        | "struct_specifier"
        | "class_specifier" => {
            if let Some(name_node) = node
                .child_by_field_name("name")
                .or_else(|| find_first_ident(node))
            {
                let name = node_text(name_node, src).trim();
                if !name.is_empty() && name.len() <= 80 {
                    let container = container_stack.last().cloned();
                    let sep = sep_for_lang(lang);
                    let qualified_name = match &container {
                        Some(c) => format!("{c}{sep}{name}"),
                        None => name.to_string(),
                    };
                    let visibility = extract_visibility(node, src, lang, name);
                    out.definitions.push(SymbolDef {
                        name: name.to_string(),
                        qualified_name,
                        kind: kind.to_string(),
                        container,
                        visibility,
                        line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                    if kind != "type_alias_declaration" {
                        container_stack.push(name.to_string());
                        pushed_container = true;
                    }
                }
            }
        }
        // Function / method definitions
        "function_item"
        | "function_definition"
        | "function_declaration"
        | "function_signature"
        | "method_declaration"
        | "method_definition"
        | "method_signature" => {
            if let Some(name_node) = node
                .child_by_field_name("name")
                .or_else(|| find_func_declarator_name(node))
                .or_else(|| find_first_ident(node))
            {
                let name = node_text(name_node, src).trim();
                if !name.is_empty() && name.len() <= 80 {
                    let container = container_stack.last().cloned();
                    let sep = sep_for_lang(lang);
                    let qualified_name = match &container {
                        Some(c) => format!("{c}{sep}{name}"),
                        None => name.to_string(),
                    };
                    let visibility = extract_visibility(node, src, lang, name);
                    out.definitions.push(SymbolDef {
                        name: name.to_string(),
                        qualified_name: qualified_name.clone(),
                        kind: kind.to_string(),
                        container,
                        visibility,
                        line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                    enclosing_stack.push(qualified_name);
                    pushed_enclosing = true;
                }
            }
        }
        // Rust `mod foo;` declarations (no body) act as module imports
        "mod_item" => {
            if node.child_by_field_name("body").is_none() {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let name = node_text(name_node, src).trim();
                    if !name.is_empty() {
                        out.imports.push(ImportRef {
                            raw: node_text(node, src).trim().to_string(),
                            module_path: format!("mod::{name}"),
                            imported_names: vec![name.to_string()],
                            alias: None,
                            line: node.start_position().row + 1,
                        });
                    }
                }
            }
        }
        // Imports across languages
        "use_declaration"
        | "import_statement"
        | "import_from_statement"
        | "import_declaration"
        | "import_or_export"
        | "library_import"
        | "preproc_include" => {
            let txt = node_text(node, src).trim();
            if !txt.is_empty() && txt.len() <= 240 {
                let imp = parse_import(txt, lang, node.start_position().row + 1);
                out.imports.push(imp);
            }
        }
        // Call sites
        "call_expression" | "call" => {
            if let Some(func) = node.child_by_field_name("function") {
                let ftxt = node_text(func, src).trim();
                let (receiver, callee) = split_callee(ftxt);
                if !callee.is_empty()
                    && callee.len() <= 64
                    && callee.chars().all(|c| c.is_alphanumeric() || c == '_')
                    && !is_common_builtin_or_keyword(&callee)
                {
                    out.calls.push(CallSite {
                        callee: callee.clone(),
                        receiver,
                        enclosing: enclosing_stack.last().cloned(),
                        line: node.start_position().row + 1,
                    });
                    out.references.insert(callee);
                }
            }
        }
        // Type references (kept compact to avoid identifier noise)
        "type_identifier" => {
            let txt = node_text(node, src).trim();
            if txt.len() >= 3
                && txt.len() <= 64
                && txt.chars().all(|c| c.is_alphanumeric() || c == '_')
                && !is_common_builtin_or_keyword(txt)
            {
                out.references.insert(txt.to_string());
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, src, lang, container_stack, enclosing_stack, out);
    }

    if pushed_enclosing {
        enclosing_stack.pop();
    }
    if pushed_container {
        container_stack.pop();
    }
}

fn split_callee(raw: &str) -> (Option<String>, String) {
    let cleaned = raw
        .trim()
        .trim_end_matches('!')
        .split('<')
        .next()
        .unwrap_or(raw)
        .trim();
    if let Some((lhs, rhs)) = cleaned.rsplit_once("::") {
        let recv = lhs.split("::").last().unwrap_or(lhs).trim();
        let recv = if recv.is_empty() || recv == "self" || recv == "Self" {
            None
        } else {
            Some(recv.to_string())
        };
        return (recv, rhs.trim().to_string());
    }
    if let Some((lhs, rhs)) = cleaned.rsplit_once('.') {
        let recv = lhs
            .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
            .find(|s| !s.is_empty())
            .unwrap_or("")
            .trim();
        let recv = if recv.is_empty() || recv == "self" || recv == "this" {
            None
        } else {
            Some(recv.to_string())
        };
        return (recv, rhs.trim().to_string());
    }
    (None, cleaned.to_string())
}

fn parse_import(raw: &str, lang: &str, line: usize) -> ImportRef {
    let mut module_path = String::new();
    let mut imported_names = Vec::new();
    let mut alias = None;

    match lang {
        "rust" => {
            let trimmed = raw
                .trim_start_matches("pub(crate)")
                .trim_start_matches("pub(super)")
                .trim_start_matches("pub ")
                .trim()
                .trim_start_matches("use ")
                .trim_end_matches(';')
                .trim();
            if let Some((left, right)) = trimmed.split_once(" as ") {
                alias = Some(right.trim().to_string());
                module_path = left.trim().to_string();
            } else if let Some((base, brace)) = trimmed.split_once('{') {
                module_path = base.trim().trim_end_matches("::").to_string();
                let inner = brace.trim_end_matches('}');
                for item in inner.split(',') {
                    let it = item.trim();
                    if it.is_empty() {
                        continue;
                    }
                    let name = it.split(" as ").next().unwrap_or(it).trim();
                    if !name.is_empty() && name != "*" {
                        imported_names.push(name.to_string());
                    }
                }
            } else {
                module_path = trimmed.to_string();
                if let Some(last) = trimmed.rsplit("::").next() {
                    let l = last.trim();
                    if !l.is_empty() && l != "*" {
                        imported_names.push(l.to_string());
                    }
                }
            }
        }
        "javascript" | "typescript" | "dart" => {
            if let Some(q_start) = raw.find(['"', '\'']) {
                let quote = raw.as_bytes()[q_start] as char;
                if let Some(q_end) = raw[q_start + 1..].find(quote) {
                    module_path = raw[q_start + 1..q_start + 1 + q_end].to_string();
                }
            }
            if let (Some(b_start), Some(b_end)) = (raw.find('{'), raw.find('}')) {
                if b_end > b_start {
                    for item in raw[b_start + 1..b_end].split(',') {
                        let it = item.trim();
                        if !it.is_empty() {
                            let name = it.split(" as ").next().unwrap_or(it).trim();
                            if !name.is_empty() {
                                imported_names.push(name.to_string());
                            }
                        }
                    }
                }
            }
            if let Some(as_pos) = raw.rfind(" as ") {
                let a = raw[as_pos + 4..]
                    .trim_end_matches(';')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim();
                if !a.is_empty() {
                    alias = Some(a.to_string());
                }
            }
        }
        "python" => {
            if let Some(rest) = raw.strip_prefix("from ") {
                if let Some((mod_part, imp_part)) = rest.split_once(" import ") {
                    module_path = mod_part.trim().to_string();
                    for item in imp_part.split(',') {
                        let it = item.trim().trim_matches(|c| c == '(' || c == ')');
                        if let Some((name, al)) = it.split_once(" as ") {
                            imported_names.push(name.trim().to_string());
                            if alias.is_none() {
                                alias = Some(al.trim().to_string());
                            }
                        } else if !it.is_empty() && it != "*" {
                            imported_names.push(it.to_string());
                        }
                    }
                }
            } else if let Some(rest) = raw.strip_prefix("import ") {
                if let Some((name, al)) = rest.split_once(" as ") {
                    module_path = name.trim().to_string();
                    alias = Some(al.trim().to_string());
                } else {
                    module_path = rest.split(',').next().unwrap_or(rest).trim().to_string();
                }
            }
        }
        "c" | "cpp" => {
            if let Some(s) = raw.find('"') {
                if let Some(e) = raw[s + 1..].find('"') {
                    module_path = raw[s + 1..s + 1 + e].to_string();
                }
            } else if let Some(s) = raw.find('<') {
                if let Some(e) = raw[s + 1..].find('>') {
                    module_path = raw[s + 1..s + 1 + e].to_string();
                }
            }
        }
        _ => {}
    }

    ImportRef {
        raw: raw.to_string(),
        module_path,
        imported_names,
        alias,
        line,
    }
}

fn find_first_ident(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if matches!(child.kind(), "identifier" | "type_identifier") {
            return Some(child);
        }
    }
    None
}

fn find_func_declarator_name(node: Node<'_>) -> Option<Node<'_>> {
    let decl = node.child_by_field_name("declarator")?;
    if matches!(decl.kind(), "identifier" | "field_identifier") {
        return Some(decl);
    }
    let mut cursor = decl.walk();
    for child in decl.children(&mut cursor) {
        if matches!(
            child.kind(),
            "identifier" | "field_identifier" | "qualified_identifier"
        ) {
            return Some(child);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_tsx_jsx_and_cxx_extensions() {
        assert!(is_supported_code_file(Path::new("src/App.tsx")));
        assert!(is_supported_code_file(Path::new("src/App.jsx")));
        assert!(is_supported_code_file(Path::new("src/engine.cxx")));
    }

    #[test]
    fn extracts_tsx_component_graph() {
        let src = r#"
import React from "react";
import { formatTitle } from "./title";

interface CardProps {
    title: string;
}

export function Card({ title }: CardProps) {
    const label = formatTitle(title);
    return <section><h1>{label}</h1></section>;
}
"#;
        let data = extract_file_graph("src/Card.tsx", [0u8; 32], src);
        assert_eq!(data.lang, "typescript");
        assert!(data.definitions.iter().any(|d| d.name == "CardProps"));
        assert!(data.definitions.iter().any(|d| d.name == "Card"));
        assert!(data.imports.iter().any(|i| i.module_path == "./title"));
        assert!(data.calls.iter().any(|c| c.callee == "formatTitle"));
    }

    #[test]
    fn extracts_jsx_component_graph() {
        let src = r#"
import { computeBadge } from "./badge";

export function BadgeView({ count }) {
    const text = computeBadge(count);
    return <span className="badge">{text}</span>;
}
"#;
        let data = extract_file_graph("src/BadgeView.jsx", [0u8; 32], src);
        assert_eq!(data.lang, "javascript");
        assert!(data.definitions.iter().any(|d| d.name == "BadgeView"));
        assert!(data.imports.iter().any(|i| i.module_path == "./badge"));
        assert!(data.calls.iter().any(|c| c.callee == "computeBadge"));
    }

    #[test]
    fn extracts_cxx_cpp_graph() {
        let src = r#"
#include "engine.hpp"

namespace core {
class Engine {
public:
    void run() {
        initialize_subsystem();
    }
};
}
"#;
        let data = extract_file_graph("src/engine.cxx", [0u8; 32], src);
        assert_eq!(data.lang, "cpp");
        assert!(data.imports.iter().any(|i| i.module_path == "engine.hpp"));
        assert!(data.definitions.iter().any(|d| d.name == "Engine"));
        assert!(data.definitions.iter().any(|d| d.name == "run"));
        assert!(data
            .calls
            .iter()
            .any(|c| c.callee == "initialize_subsystem"));
    }
}
