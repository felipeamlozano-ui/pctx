use std::collections::HashSet;
use std::path::Path;

use tree_sitter::{Language, Node, Parser};

#[derive(Debug, Clone)]
pub struct SymbolDef {
    pub name: String,
    pub kind: String,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct FileGraphData {
    pub path: String,
    pub blake3_hash: [u8; 32],
    pub definitions: Vec<SymbolDef>,
    pub references: HashSet<String>,
    pub imports: Vec<String>,
}

pub fn is_supported_code_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "dart" | "c" | "h" | "cpp" | "cc" | "hpp")
    )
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
        "cpp" | "cc" | "hpp" => Some(tree_sitter_cpp::LANGUAGE.into()),
        _ => None,
    }
}

pub fn extract_file_graph(path: &str, blake3_hash: [u8; 32], content: &str) -> FileGraphData {
    let mut data = FileGraphData {
        path: path.to_string(),
        blake3_hash,
        definitions: Vec::new(),
        references: HashSet::new(),
        imports: Vec::new(),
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
    walk_node(tree.root_node(), src, &mut data);
    data
}

fn node_text<'a>(node: Node<'a>, src: &'a [u8]) -> &'a str {
    node.utf8_text(src).unwrap_or("")
}

fn walk_node(node: Node<'_>, src: &[u8], out: &mut FileGraphData) {
    let kind = node.kind();
    match kind {
        // Definitions across Rust / Python / JS / TS / Dart / C / C++
        "function_item"
        | "function_definition"
        | "function_declaration"
        | "function_signature"
        | "method_declaration"
        | "method_definition"
        | "method_signature"
        | "struct_item"
        | "enum_item"
        | "trait_item"
        | "class_declaration"
        | "class_definition"
        | "interface_declaration"
        | "type_alias_declaration" => {
            if let Some(name_node) = node
                .child_by_field_name("name")
                .or_else(|| find_first_ident(node))
            {
                let name = node_text(name_node, src).trim();
                if !name.is_empty() && name.len() <= 80 {
                    out.definitions.push(SymbolDef {
                        name: name.to_string(),
                        kind: kind.to_string(),
                        line: node.start_position().row + 1,
                    });
                }
            }
        }
        // Imports
        "use_declaration"
        | "import_statement"
        | "import_from_statement"
        | "import_declaration"
        | "import_or_export"
        | "library_import"
        | "preproc_include" => {
            let txt = node_text(node, src).trim();
            if !txt.is_empty() && txt.len() <= 200 {
                out.imports.push(txt.to_string());
            }
        }
        // Call & type references
        "call_expression" | "call" | "type_identifier" | "identifier" => {
            let txt = node_text(node, src).trim();
            if kind == "identifier" || kind == "type_identifier" {
                if txt.len() >= 3 && txt.len() <= 64 && txt.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    out.references.insert(txt.to_string());
                }
            } else if let Some(func) = node.child_by_field_name("function") {
                let ftxt = node_text(func, src);
                for part in ftxt.split(|c: char| !c.is_alphanumeric() && c != '_') {
                    if part.len() >= 3 && part.len() <= 64 {
                        out.references.insert(part.to_string());
                    }
                }
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, src, out);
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
