// Formatos de respuesta: detección, formateo (pretty), resaltado de sintaxis
// y vista previa simplificada de HTML.

use eframe::egui::text::LayoutJob;
use eframe::egui::{Color32, FontId, TextFormat};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum BodyFormat {
    Auto,
    Json,
    Xml,
    Html,
    Text,
}

impl BodyFormat {
    pub const ALL: [BodyFormat; 5] = [Self::Auto, Self::Json, Self::Xml, Self::Html, Self::Text];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Json => "JSON",
            Self::Xml => "XML",
            Self::Html => "HTML",
            Self::Text => "Text",
        }
    }
}

/// Decide el formato a partir del Content-Type y, si no basta, del contenido.
pub fn detect(content_type: Option<&str>, body: &str) -> BodyFormat {
    if let Some(ct) = content_type {
        let ct = ct.to_ascii_lowercase();
        if ct.contains("json") {
            return BodyFormat::Json;
        }
        if ct.contains("html") {
            return BodyFormat::Html;
        }
        if ct.contains("xml") {
            return BodyFormat::Xml;
        }
    }
    let t = body.trim_start();
    let lower: String = t.chars().take(200).collect::<String>().to_ascii_lowercase();
    if (t.starts_with('{') || t.starts_with('['))
        && serde_json::from_str::<serde_json::Value>(body).is_ok()
    {
        BodyFormat::Json
    } else if lower.starts_with("<!doctype html") || lower.contains("<html") {
        BodyFormat::Html
    } else if t.starts_with('<') {
        BodyFormat::Xml
    } else {
        BodyFormat::Text
    }
}

/// Devuelve el body formateado según el formato (que no debe ser Auto).
pub fn pretty(format: BodyFormat, body: &str) -> Result<String, String> {
    match format {
        BodyFormat::Json => serde_json::from_str::<serde_json::Value>(body)
            .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default())
            .map_err(|e| format!("No es JSON válido: {e}")),
        BodyFormat::Xml => Ok(indent_markup(body, false)),
        BodyFormat::Html => Ok(indent_markup(body, true)),
        BodyFormat::Text | BodyFormat::Auto => Ok(body.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Tokenizador de marcado (XML/HTML)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum MKind {
    Text,
    Open(String),
    Close(String),
    SelfClose,
    Comment,
    Other, // <?xml ?>, <!DOCTYPE>, CDATA
}

#[derive(Debug, Clone)]
pub struct MTok<'a> {
    pub kind: MKind,
    pub text: &'a str,
}

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

fn tag_name(tag: &str) -> String {
    tag.trim_start_matches(['<', '/'])
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Busca el '>' que cierra una etiqueta, ignorando los que están entre comillas.
fn find_tag_end(s: &str, from: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, &b) in s.as_bytes().iter().enumerate().skip(from) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
    }
    None
}

/// Divide el marcado en tokens contiguos (la concatenación de todos es el texto original).
pub fn markup_tokens(src: &str, html: bool) -> Vec<MTok<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    let len = src.len();
    let lower_src = if html {
        src.to_ascii_lowercase()
    } else {
        String::new()
    };

    while i < len {
        let rest = &src[i..];
        if !rest.starts_with('<') {
            let end = rest.find('<').map_or(len, |p| i + p);
            out.push(MTok {
                kind: MKind::Text,
                text: &src[i..end],
            });
            i = end;
            continue;
        }
        let (kind, end) = if rest.starts_with("<!--") {
            (MKind::Comment, rest.find("-->").map_or(len, |p| i + p + 3))
        } else if rest.starts_with("<![CDATA[") {
            (MKind::Other, rest.find("]]>").map_or(len, |p| i + p + 3))
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            (MKind::Other, find_tag_end(src, i).map_or(len, |p| p + 1))
        } else if rest.starts_with("</") {
            let end = find_tag_end(src, i).map_or(len, |p| p + 1);
            (MKind::Close(tag_name(&src[i..end])), end)
        } else if rest[1..].starts_with(|c: char| c.is_alphabetic()) {
            let end = find_tag_end(src, i).map_or(len, |p| p + 1);
            let tag = &src[i..end];
            if tag.ends_with("/>") {
                (MKind::SelfClose, end)
            } else {
                (MKind::Open(tag_name(tag)), end)
            }
        } else {
            // Un '<' suelto: se trata como texto.
            let end = rest[1..].find('<').map_or(len, |p| i + 1 + p);
            (MKind::Text, end)
        };
        let raw_name = match &kind {
            MKind::Open(n) if html && (n == "script" || n == "style") => Some(n.clone()),
            _ => None,
        };
        out.push(MTok {
            kind,
            text: &src[i..end],
        });
        i = end;

        // En HTML, el contenido de <script> y <style> es texto literal.
        if let Some(name) = raw_name {
            let close = lower_src[i..]
                .find(&format!("</{name}"))
                .map_or(len, |p| i + p);
            if close > i {
                out.push(MTok {
                    kind: MKind::Text,
                    text: &src[i..close],
                });
            }
            i = close;
        }
    }
    out
}

/// Reindenta XML/HTML. Los elementos con un texto corto se dejan en una línea.
pub fn indent_markup(src: &str, html: bool) -> String {
    let tokens: Vec<MTok> = markup_tokens(src, html)
        .into_iter()
        .filter(|t| !(t.kind == MKind::Text && t.text.trim().is_empty()))
        .collect();
    let mut out = String::with_capacity(src.len() + src.len() / 4);
    let mut depth: usize = 0;
    let line = |depth: usize, text: &str, out: &mut String| {
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str(text);
        out.push('\n');
    };

    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        match &tok.kind {
            MKind::Open(name) => {
                let is_void = html && VOID_ELEMENTS.contains(&name.as_str());
                // <tag>texto corto</tag> en una sola línea
                if !is_void {
                    if let (Some(t), Some(c)) = (tokens.get(i + 1), tokens.get(i + 2)) {
                        let short = t.text.trim();
                        if t.kind == MKind::Text
                            && c.kind == MKind::Close(name.clone())
                            && short.len() <= 80
                            && !short.contains('\n')
                        {
                            line(depth, &format!("{}{}{}", tok.text, short, c.text), &mut out);
                            i += 3;
                            continue;
                        }
                    }
                    if let Some(c) = tokens.get(i + 1) {
                        if c.kind == MKind::Close(name.clone()) {
                            line(depth, &format!("{}{}", tok.text, c.text), &mut out);
                            i += 2;
                            continue;
                        }
                    }
                }
                line(depth, tok.text, &mut out);
                if !is_void {
                    depth += 1;
                }
            }
            MKind::Close(_) => {
                depth = depth.saturating_sub(1);
                line(depth, tok.text, &mut out);
            }
            MKind::Text => {
                for l in tok.text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    line(depth, l, &mut out);
                }
            }
            _ => line(depth, tok.text.trim(), &mut out),
        }
        i += 1;
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

// ---------------------------------------------------------------------------
// Resaltado de sintaxis
// ---------------------------------------------------------------------------

/// Hasta este tamaño el body se dibuja como un solo bloque (se puede seleccionar todo).
pub const MAX_HIGHLIGHT: usize = 300 * 1024;
/// Hasta este tamaño se colorea; por encima de `MAX_HIGHLIGHT` se dibuja línea a línea
/// (solo las líneas visibles), así los JSON grandes siguen siendo fluidos.
pub const MAX_COLORED: usize = 20 * 1024 * 1024;

/// Parte un texto coloreado en una línea por elemento (sin el salto de línea).
pub fn split_lines(job: &LayoutJob) -> Vec<LayoutJob> {
    let mut lines = vec![];
    let mut line = LayoutJob::default();
    for section in &job.sections {
        let text = &job.text[section.byte_range.start.0..section.byte_range.end.0];
        let mut pieces = text.split('\n').peekable();
        while let Some(piece) = pieces.next() {
            if !piece.is_empty() {
                line.append(piece, 0.0, section.format.clone());
            }
            if pieces.peek().is_some() {
                lines.push(std::mem::take(&mut line));
            }
        }
    }
    lines.push(line);
    lines
}

/// Colores del resaltado (distintos para tema oscuro y claro).
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub text: Color32,
    pub punct: Color32,
    pub key: Color32,
    pub string: Color32,
    pub number: Color32,
    pub keyword: Color32,
    pub comment: Color32,
    pub gutter: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            text: Color32::from_rgb(212, 212, 212),
            punct: Color32::from_rgb(170, 170, 170),
            key: Color32::from_rgb(156, 220, 254),
            string: Color32::from_rgb(206, 145, 120),
            number: Color32::from_rgb(181, 206, 168),
            keyword: Color32::from_rgb(86, 156, 214),
            comment: Color32::from_rgb(106, 153, 85),
            gutter: Color32::from_rgb(110, 118, 129),
        }
    } else {
        Palette {
            text: Color32::from_rgb(30, 30, 30),
            punct: Color32::from_rgb(80, 80, 80),
            key: Color32::from_rgb(4, 81, 165),
            string: Color32::from_rgb(163, 21, 21),
            number: Color32::from_rgb(9, 134, 88),
            keyword: Color32::from_rgb(0, 0, 220),
            comment: Color32::from_rgb(0, 128, 0),
            gutter: Color32::from_rgb(150, 150, 150),
        }
    }
}

struct Painter {
    job: LayoutJob,
    font: FontId,
    pal: Palette,
}

impl Painter {
    fn new(font: FontId, pal: Palette) -> Self {
        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        Self { job, font, pal }
    }
    fn add(&mut self, text: &str, color: Color32) {
        if !text.is_empty() {
            self.job
                .append(text, 0.0, TextFormat::simple(self.font.clone(), color));
        }
    }
}

/// Texto con colores según el formato. Para textos muy grandes no se colorea.
/// Quita los comentarios `//` (hasta el final de la línea) que no estén dentro de un texto
/// entre comillas, y las comas que quedan colgando antes de `}` o `]` al comentar la última
/// línea. Las líneas que eran solo comentario desaparecen. Devuelve None si no había comentarios.
pub fn strip_comments(s: &str) -> Option<String> {
    if !s.contains("//") {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut found = false;
    for line in s.split_inclusive('\n') {
        let b = line.as_bytes();
        let (mut i, mut in_str, mut cut) = (0, false, None);
        while i < b.len() {
            match b[i] {
                b'\\' if in_str => i += 1,
                b'"' => in_str = !in_str,
                b'/' if !in_str && b.get(i + 1) == Some(&b'/') => {
                    cut = Some(i);
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        match cut {
            None => out.push_str(line),
            Some(k) => {
                found = true;
                let code = line[..k].trim_end();
                if !code.trim().is_empty() {
                    out.push_str(code);
                    if line.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
        }
    }
    if !found {
        return None;
    }
    // Comas colgantes: `,` seguida (saltando espacios) de `}` o `]`, fuera de textos.
    let b = out.as_bytes();
    let mut clean = String::with_capacity(out.len());
    let (mut in_str, mut i) = (false, 0);
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                clean.push_str(&out[i..(i + 2).min(b.len())]);
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
        } else if c == b'"' {
            in_str = true;
        } else if c == b',' {
            let next = out[i + 1..].trim_start();
            if next.starts_with('}') || next.starts_with(']') {
                i += 1;
                continue;
            }
        }
        let ch = out[i..].chars().next().unwrap_or(' ');
        clean.push(ch);
        i += ch.len_utf8();
    }
    Some(clean)
}

pub fn highlight(format: BodyFormat, text: &str, font: FontId, pal: Palette) -> LayoutJob {
    let mut p = Painter::new(font, pal);
    if text.len() > MAX_COLORED {
        p.add(text, pal.text);
        return p.job;
    }
    match format {
        BodyFormat::Json => highlight_json(&mut p, text),
        BodyFormat::Xml => highlight_markup(&mut p, text, false),
        BodyFormat::Html => highlight_markup(&mut p, text, true),
        _ => p.add(text, pal.text),
    }
    p.job
}

fn highlight_json(p: &mut Painter, s: &str) {
    let b = s.as_bytes();
    let mut i = 0;
    let mut plain_start = 0;
    while i < b.len() {
        let c = b[i];
        let (end, color) = if c == b'"' {
            let mut j = i + 1;
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let end = (j + 1).min(b.len());
            let next = s[end..].trim_start();
            (
                end,
                if next.starts_with(':') {
                    p.pal.key
                } else {
                    p.pal.string
                },
            )
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            // Comentario // (olloView lo quita antes de enviar).
            let end = s[i..].find('\n').map_or(b.len(), |k| i + k);
            (end, p.pal.comment)
        } else if c == b'-' || c.is_ascii_digit() {
            let mut j = i + 1;
            while j < b.len()
                && (b[j].is_ascii_digit() || matches!(b[j], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                j += 1;
            }
            (j, p.pal.number)
        } else if c.is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_alphabetic() {
                j += 1;
            }
            (j, p.pal.keyword)
        } else {
            i += 1;
            continue;
        };
        p.add(&s[plain_start..i], p.pal.punct);
        p.add(&s[i..end], color);
        i = end;
        plain_start = end;
    }
    p.add(&s[plain_start..], p.pal.punct);
}

fn highlight_markup(p: &mut Painter, s: &str, html: bool) {
    for tok in markup_tokens(s, html) {
        match tok.kind {
            MKind::Text => p.add(tok.text, p.pal.text),
            MKind::Comment => p.add(tok.text, p.pal.comment),
            MKind::Other => p.add(tok.text, p.pal.punct),
            _ => highlight_tag(p, tok.text),
        }
    }
}

/// Colorea una etiqueta: <nombre attr="valor">
fn highlight_tag(p: &mut Painter, tag: &str) {
    let b = tag.as_bytes();
    let mut i = 0;
    // "<" o "</"
    while i < b.len() && (b[i] == b'<' || b[i] == b'/') {
        i += 1;
    }
    p.add(&tag[..i], p.pal.punct);
    let name_end = tag[i..]
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .map_or(b.len(), |x| i + x);
    p.add(&tag[i..name_end], p.pal.keyword);
    i = name_end;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            let end = tag[i + 1..]
                .find(c as char)
                .map_or(b.len(), |x| i + 1 + x + 1);
            p.add(&tag[i..end], p.pal.string);
            i = end;
        } else if c.is_ascii_alphabetic() {
            let end = tag[i..]
                .find(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.')))
                .map_or(b.len(), |x| i + x);
            p.add(&tag[i..end], p.pal.key);
            i = end;
        } else {
            let end = tag[i..]
                .find(|ch: char| ch.is_alphabetic() || ch == '"' || ch == '\'')
                .map_or(b.len(), |x| i + x)
                .max(i + 1);
            p.add(&tag[i..end], p.pal.punct);
            i = end;
        }
    }
}

// ---------------------------------------------------------------------------
// Vista previa simplificada de HTML
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading(u8, String),
    Para(String),
    Item(String),
    Pre(String),
    Rule,
}

#[derive(Debug, Clone, Default)]
pub struct HtmlPreview {
    pub title: Option<String>,
    pub blocks: Vec<Block>,
}

const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "tr",
    "table",
    "section",
    "article",
    "header",
    "footer",
    "nav",
    "main",
    "blockquote",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "hr",
    "dl",
    "dt",
    "dd",
    "body",
    "aside",
    "figure",
];

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let Some(end) = rest
            .char_indices()
            .take_while(|(i, _)| *i < 12)
            .find(|(_, c)| *c == ';')
            .map(|(i, _)| i)
        else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "copy" => Some('©'),
            "reg" => Some('®'),
            "hellip" => Some('…'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn html_preview(src: &str) -> HtmlPreview {
    let mut preview = HtmlPreview::default();
    let mut buf = String::new();
    let mut skip_depth = 0usize; // dentro de <script>, <style>, <head>…
    let mut in_title = false;
    let mut heading: Option<u8> = None;
    let mut in_li = false;
    let mut in_pre = false;

    let flush = |buf: &mut String,
                 blocks: &mut Vec<Block>,
                 heading: Option<u8>,
                 in_li: bool,
                 in_pre: bool| {
        let text = if in_pre {
            buf.trim_matches('\n').to_string()
        } else {
            collapse_ws(&decode_entities(buf))
        };
        let text = if in_pre { decode_entities(&text) } else { text };
        if !text.trim().is_empty() {
            blocks.push(match (heading, in_li, in_pre) {
                (_, _, true) => Block::Pre(text),
                (Some(h), _, _) => Block::Heading(h, text),
                (_, true, _) => Block::Item(text),
                _ => Block::Para(text),
            });
        }
        buf.clear();
    };

    for tok in markup_tokens(src, true) {
        match &tok.kind {
            MKind::Open(n)
                if matches!(
                    n.as_str(),
                    "script" | "style" | "noscript" | "svg" | "template"
                ) =>
            {
                skip_depth += 1
            }
            MKind::Close(n)
                if matches!(
                    n.as_str(),
                    "script" | "style" | "noscript" | "svg" | "template"
                ) =>
            {
                skip_depth = skip_depth.saturating_sub(1)
            }
            MKind::Open(n) if n == "title" => in_title = true,
            MKind::Close(n) if n == "title" => in_title = false,
            MKind::Text if in_title => {
                let t = collapse_ws(&decode_entities(tok.text));
                if !t.is_empty() {
                    preview.title = Some(t);
                }
            }
            MKind::Text if skip_depth == 0 => buf.push_str(tok.text),
            MKind::Open(n) | MKind::Close(n)
                if skip_depth == 0 && BLOCK_TAGS.contains(&n.as_str()) =>
            {
                flush(&mut buf, &mut preview.blocks, heading, in_li, in_pre);
                let opening = matches!(tok.kind, MKind::Open(_));
                match n.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        heading = if opening { n[1..].parse().ok() } else { None }
                    }
                    "li" => in_li = opening,
                    "pre" => in_pre = opening,
                    "hr" => preview.blocks.push(Block::Rule),
                    _ => {}
                }
            }
            MKind::SelfClose if skip_depth == 0 && tag_name(tok.text) == "br" => {
                flush(&mut buf, &mut preview.blocks, heading, in_li, in_pre)
            }
            MKind::SelfClose if skip_depth == 0 && tag_name(tok.text) == "hr" => {
                flush(&mut buf, &mut preview.blocks, heading, in_li, in_pre);
                preview.blocks.push(Block::Rule);
            }
            _ => {}
        }
    }
    flush(&mut buf, &mut preview.blocks, heading, in_li, in_pre);
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comentarios_en_el_body() {
        let body = "{\n  // quién hace la petición\n  \"url\": \"https://x.com/a//b\", // la URL no se toca\n  \"n\": 1,\n  // \"viejo\": 2\n}";
        let clean = strip_comments(body).unwrap();
        let v: serde_json::Value = serde_json::from_str(&clean).unwrap();
        assert_eq!(v["url"], "https://x.com/a//b");
        assert_eq!(v["n"], 1);
        assert!(v.get("viejo").is_none());
        // «//» dentro de un texto no es comentario.
        assert_eq!(strip_comments("{\"a\": \"http://x\"}"), None);
    }

    #[test]
    fn detects_formats() {
        assert_eq!(
            detect(Some("application/json; charset=utf-8"), ""),
            BodyFormat::Json
        );
        assert_eq!(
            detect(Some("application/problem+json"), ""),
            BodyFormat::Json
        );
        assert_eq!(detect(Some("text/html"), ""), BodyFormat::Html);
        assert_eq!(detect(Some("application/soap+xml"), ""), BodyFormat::Xml);
        assert_eq!(detect(Some("text/plain"), "{\"a\":1}"), BodyFormat::Json);
        assert_eq!(
            detect(None, "<!DOCTYPE html><html></html>"),
            BodyFormat::Html
        );
        assert_eq!(detect(None, "<?xml version=\"1.0\"?><a/>"), BodyFormat::Xml);
        assert_eq!(detect(None, "hola"), BodyFormat::Text);
        assert_eq!(detect(None, "{no json"), BodyFormat::Text);
    }

    #[test]
    fn json_pretty_keeps_key_order() {
        let p = pretty(BodyFormat::Json, r#"{"z":1,"a":[true,null]}"#).unwrap();
        assert_eq!(p, "{\n  \"z\": 1,\n  \"a\": [\n    true,\n    null\n  ]\n}");
        assert!(pretty(BodyFormat::Json, "{x").is_err());
    }

    #[test]
    fn xml_indent() {
        let p = pretty(BodyFormat::Xml, r#"<?xml version="1.0"?><root><item id="1">Uno</item><empty/><list><a>x</a></list></root>"#).unwrap();
        assert_eq!(
            p,
            "<?xml version=\"1.0\"?>\n<root>\n  <item id=\"1\">Uno</item>\n  <empty/>\n  <list>\n    <a>x</a>\n  </list>\n</root>"
        );
    }

    #[test]
    fn html_indent_handles_void_and_script() {
        let p = pretty(BodyFormat::Html, "<html><head><meta charset=utf-8><script>if (a<b) x();</script></head><body><br><p>Hola</p></body></html>").unwrap();
        assert!(
            p.contains("  <head>\n    <meta charset=utf-8>\n    <script>if (a<b) x();</script>"),
            "{p}"
        );
        assert!(p.contains("    <br>\n    <p>Hola</p>"), "{p}");
    }

    #[test]
    fn tokens_cover_whole_input() {
        let src = "<a href=\"x>y\">t</a><!-- c --> fin";
        let joined: String = markup_tokens(src, true).iter().map(|t| t.text).collect();
        assert_eq!(joined, src);
    }

    #[test]
    fn highlight_covers_text() {
        let text = "{\n  \"a\": \"b\",\n  \"n\": -1.5e3\n}";
        assert_eq!(
            highlight(
                BodyFormat::Json,
                text,
                FontId::monospace(12.0),
                palette(true)
            )
            .text,
            text
        );
        let xml = "<a x=\"1\">hi</a>";
        assert_eq!(
            highlight(
                BodyFormat::Xml,
                xml,
                FontId::monospace(12.0),
                palette(false)
            )
            .text,
            xml
        );
        let lines = split_lines(&highlight(
            BodyFormat::Json,
            text,
            FontId::monospace(12.0),
            palette(true),
        ));
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            text.split('\n').collect::<Vec<_>>()
        );
    }

    #[test]
    fn html_preview_blocks() {
        let html = "<html><head><title>Mi &amp; página</title><style>p{}</style></head>\
                    <body><h1>Hola</h1><p>Texto   con <b>negrita</b>.</p><ul><li>Uno</li><li>Dos</li></ul>\
                    <script>alert(1)</script><hr><pre>a\n  b</pre></body></html>";
        let p = html_preview(html);
        assert_eq!(p.title.as_deref(), Some("Mi & página"));
        assert_eq!(
            p.blocks,
            vec![
                Block::Heading(1, "Hola".into()),
                Block::Para("Texto con negrita.".into()),
                Block::Item("Uno".into()),
                Block::Item("Dos".into()),
                Block::Rule,
                Block::Pre("a\n  b".into()),
            ]
        );
    }

    #[test]
    fn entities() {
        assert_eq!(
            decode_entities("a &lt;b&gt; &#241; &#xF1; &foo; &"),
            "a <b> ñ ñ &foo; &"
        );
    }
}
