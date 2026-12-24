//! What the rules know about a source file: its tokens, functions, types and dropped results,
//! with the test code marked.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// One token and the line it stands on.
pub struct Token {
    pub text: String,
    pub line: usize,
    pub test: bool,
}

/// A function with a body.
pub struct Function {
    pub name: String,
    pub line: usize,
    pub test: bool,
    /// The body's tokens, without comments and layout.
    pub body: String,
    /// How many tokens that is.
    pub size: usize,
}

/// A struct or enum with its derives and `(name, type)` fields.
pub struct Type {
    pub name: String,
    pub line: usize,
    pub test: bool,
    pub derives: Vec<String>,
    pub fields: Vec<(String, String)>,
}

/// `let _ = …;`
pub struct Dropped {
    pub line: usize,
    pub test: bool,
    /// The expression's tokens, joined with spaces.
    pub value: String,
}

/// One parsed file.
pub struct Source {
    /// Relative to the repository root, with `/`.
    pub path: String,
    pub lines: Vec<String>,
    /// Lines outside test code.
    pub code_lines: usize,
    pub tokens: Vec<Token>,
    pub functions: Vec<Function>,
    /// `pub` functions outside trait impls, by name and line.
    pub public: Vec<(String, usize)>,
    pub types: Vec<Type>,
    pub dropped: Vec<Dropped>,
}

impl Source {
    /// Parses `text`.
    ///
    /// # Errors
    ///
    /// The text is not Rust.
    pub fn parse(path: &str, text: &str) -> Result<Self, String> {
        let file = syn::parse_file(text).map_err(|e| format!("{path}: {e}"))?;
        let mut collect = Collect {
            in_test: is_test_file(path),
            ..Collect::default()
        };
        collect.visit_file(&file);
        let mut tokens = Vec::new();
        flatten(file.to_token_stream(), &mut tokens);
        for token in &mut tokens {
            token.test = is_test_file(path)
                || collect
                    .test_lines
                    .iter()
                    .any(|(from, to)| (*from..=*to).contains(&token.line));
        }
        let is_test = |n: usize| {
            collect
                .test_lines
                .iter()
                .any(|(a, b)| (*a..=*b).contains(&n))
        };
        let all = text.lines().count();
        let code_lines = if is_test_file(path) {
            0
        } else {
            (1..=all).filter(|n| !is_test(*n)).count()
        };
        Ok(Self {
            path: path.to_owned(),
            code_lines,
            lines: text.lines().map(str::to_owned).collect(),
            tokens,
            functions: collect.functions,
            public: collect.public,
            types: collect.types,
            dropped: collect.dropped,
        })
    }

    /// Whether a comment stands on `line` or on the line above it.
    pub fn commented(&self, line: usize) -> bool {
        let text = |n: usize| self.lines.get(n.wrapping_sub(1)).map_or("", |l| l.trim());
        text(line).contains("// ") || text(line.wrapping_sub(1)).starts_with("//")
    }
}

/// Integration tests, and the crates that exist for tests.
fn is_test_file(path: &str) -> bool {
    path.starts_with("tests/")
        || path.contains("/tests/")
        || path.starts_with("crates/cylinder-plugin-conformance/")
}

fn flatten(stream: TokenStream, out: &mut Vec<Token>) {
    let token = |text: String, line: usize| Token {
        text,
        line,
        test: false,
    };
    for tree in stream {
        let line = tree.span().start().line;
        if let TokenTree::Group(group) = tree {
            let (open, close) = match group.delimiter() {
                Delimiter::Parenthesis => ("(", ")"),
                Delimiter::Brace => ("{", "}"),
                Delimiter::Bracket => ("[", "]"),
                Delimiter::None => ("", ""),
            };
            out.push(token(open.to_owned(), line));
            flatten(group.stream(), out);
            out.push(token(close.to_owned(), group.span_close().end().line));
        } else {
            out.push(token(tree.to_string(), line));
        }
    }
}

#[derive(Default)]
struct Collect {
    in_test: bool,
    in_trait_impl: bool,
    test_lines: Vec<(usize, usize)>,
    functions: Vec<Function>,
    public: Vec<(String, usize)>,
    types: Vec<Type>,
    dropped: Vec<Dropped>,
}

impl Collect {
    /// Runs `inner` with the test flag set when `attrs` mark a test item.
    fn item(
        &mut self,
        attrs: &[syn::Attribute],
        item: &impl Spanned,
        inner: impl FnOnce(&mut Self),
    ) {
        let before = self.in_test;
        if attrs.iter().any(is_test_attribute) {
            self.in_test = true;
            self.test_lines
                .push((item.span().start().line, item.span().end().line));
        }
        inner(self);
        self.in_test = before;
    }

    fn function(&mut self, sig: &syn::Signature, block: &syn::Block) {
        let mut tokens = Vec::new();
        flatten(block.to_token_stream(), &mut tokens);
        let body: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        self.functions.push(Function {
            name: sig.ident.to_string(),
            line: sig.ident.span().start().line,
            test: self.in_test,
            size: body.len(),
            body: body.join(" "),
        });
    }

    fn public(&mut self, vis: &syn::Visibility, sig: &syn::Signature) {
        if matches!(vis, syn::Visibility::Public(_)) && !self.in_test && !self.in_trait_impl {
            self.public
                .push((sig.ident.to_string(), sig.ident.span().start().line));
        }
    }

    fn shape(
        &mut self,
        name: &syn::Ident,
        attrs: &[syn::Attribute],
        fields: Vec<(String, String)>,
    ) {
        self.types.push(Type {
            name: name.to_string(),
            line: name.span().start().line,
            test: self.in_test,
            derives: derives(attrs),
            fields,
        });
    }
}

/// `#[test]`, `#[tokio::test]` or `#[cfg(test)]`.
fn is_test_attribute(attr: &syn::Attribute) -> bool {
    let name = attr.path().segments.last().map(|s| s.ident.to_string());
    match (name.as_deref(), &attr.meta) {
        (Some("test"), _) => true,
        (Some("cfg"), syn::Meta::List(list)) => list.tokens.to_string() == "test",
        _ => false,
    }
}

fn derives(attrs: &[syn::Attribute]) -> Vec<String> {
    let mut out = Vec::new();
    for attr in attrs.iter().filter(|x| x.path().is_ident("derive")) {
        // A derive that does not parse is a compile error elsewhere.
        let _ = attr.parse_nested_meta(|meta| {
            out.extend(meta.path.segments.last().map(|s| s.ident.to_string()));
            Ok(())
        });
    }
    out
}

fn fields(fields: &syn::Fields) -> Vec<(String, String)> {
    fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let name = f
                .ident
                .as_ref()
                .map_or_else(|| i.to_string(), ToString::to_string);
            (name, f.ty.to_token_stream().to_string().replace(' ', ""))
        })
        .collect()
}

impl<'a> Visit<'a> for Collect {
    fn visit_item_mod(&mut self, node: &'a syn::ItemMod) {
        self.item(&node.attrs, node, |s| visit::visit_item_mod(s, node));
    }

    fn visit_item_fn(&mut self, node: &'a syn::ItemFn) {
        self.item(&node.attrs, node, |s| {
            s.function(&node.sig, &node.block);
            s.public(&node.vis, &node.sig);
            visit::visit_item_fn(s, node);
        });
    }

    fn visit_item_impl(&mut self, node: &'a syn::ItemImpl) {
        self.item(&node.attrs, node, |s| {
            let before = std::mem::replace(&mut s.in_trait_impl, node.trait_.is_some());
            visit::visit_item_impl(s, node);
            s.in_trait_impl = before;
        });
    }

    fn visit_impl_item_fn(&mut self, node: &'a syn::ImplItemFn) {
        self.item(&node.attrs, node, |s| {
            s.function(&node.sig, &node.block);
            s.public(&node.vis, &node.sig);
            visit::visit_impl_item_fn(s, node);
        });
    }

    fn visit_item_struct(&mut self, node: &'a syn::ItemStruct) {
        self.item(&node.attrs, node, |s| {
            s.shape(&node.ident, &node.attrs, fields(&node.fields));
        });
    }

    fn visit_item_enum(&mut self, node: &'a syn::ItemEnum) {
        self.item(&node.attrs, node, |s| {
            let all = node.variants.iter().flat_map(|v| {
                let only = v.fields.len() == 1;
                fields(&v.fields).into_iter().map(move |(name, ty)| {
                    let name = if only && name == "0" {
                        v.ident.to_string()
                    } else {
                        name
                    };
                    (name, ty)
                })
            });
            s.shape(&node.ident, &node.attrs, all.collect());
        });
    }

    fn visit_local(&mut self, node: &'a syn::Local) {
        if let (syn::Pat::Wild(_), Some(init)) = (&node.pat, &node.init) {
            self.dropped.push(Dropped {
                line: node.span().start().line,
                test: self.in_test,
                value: init.expr.to_token_stream().to_string(),
            });
        }
        visit::visit_local(self, node);
    }
}
