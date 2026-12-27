//! HTML 文字列の中の開始タグと属性を、引用符を考慮して読み取る小さなヘルパー

use std::ops::Range;

/// 開始タグの終わり（`>` の次の位置）。引用符の中の `>` は無視する。
/// 引用符が閉じていない壊れたタグは、最初の `>` を終わりとみなす
fn tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (i, b) in html.bytes().enumerate().skip(start) {
        match (quote, b) {
            (None, b'>') => return Some(i + 1),
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), _) if q == b => quote = None,
            _ => {}
        }
    }
    html[start..].find('>').map(|i| start + i + 1)
}

/// `from` 以降の `<img ...>`（大文字小文字を問わない）の範囲
fn next_img_tag(html: &str, from: usize) -> Option<Range<usize>> {
    let bytes = html.as_bytes();
    let mut i = from;
    while let Some(rel) = html[i..].find('<') {
        let start = i + rel;
        let name_end = start + 4;
        let is_img = bytes
            .get(start + 1..name_end)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"img"))
            && bytes
                .get(name_end)
                .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'));
        if is_img {
            return Some(start..tag_end(html, start)?);
        }
        i = start + 1;
    }
    None
}

/// 属性の値の範囲と、引用符で囲まれているか
fn attr_value(tag: &str, wanted: &str) -> Option<(Range<usize>, bool)> {
    let bytes = tag.as_bytes();
    let mut i = 1 + bytes[1..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() || matches!(bytes[i], b'/' | b'>') {
            i += 1;
            continue;
        }
        let name_start = i;
        i += 1;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'>' | b'/')
        {
            i += 1;
        }
        let name = &tag[name_start..i];
        let skip_space = |mut at: usize| {
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            at
        };
        let eq = skip_space(i);
        if bytes.get(eq) != Some(&b'=') {
            continue;
        }
        let value_start = skip_space(eq + 1);
        let (range, quoted) = match bytes.get(value_start) {
            Some(&q @ (b'"' | b'\'')) => {
                let from = value_start + 1;
                let len = tag[from..].find(q as char)?;
                (from..from + len, true)
            }
            Some(_) => {
                let len = bytes[value_start..]
                    .iter()
                    .take_while(|b| !b.is_ascii_whitespace() && **b != b'>')
                    .count();
                (value_start..value_start + len, false)
            }
            None => return None,
        };
        i = range.end + usize::from(quoted);
        if name.eq_ignore_ascii_case(wanted) {
            return Some((range, quoted));
        }
    }
    None
}

/// HTML 中のすべての `<img>` の `src` の値を順に渡し、`Some` が返れば書き換える
pub(crate) fn rewrite_img_srcs(html: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(tag) = next_img_tag(html, from) {
        from = tag.end;
        let Some((value, quoted)) = attr_value(&html[tag.clone()], "src") else {
            continue;
        };
        let value = tag.start + value.start..tag.start + value.end;
        if let Some(new_value) = f(html[value.clone()].trim()) {
            out.push_str(&html[copied..value.start]);
            let quote = if quoted { "" } else { "\"" };
            out.push_str(quote);
            out.push_str(&new_value);
            out.push_str(quote);
            copied = value.end;
        }
    }
    out.push_str(&html[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_img_src_however_it_is_written() {
        let html = concat!(
            r#"<img src=images/a.png> <IMG SRC="b.png"/> <img alt="a > b" src='c.png'>"#,
            r#"<img data-src="x.png" src = "d.png"><imgx src="no"><img alt="src='no'">"#,
        );
        let mut seen = Vec::new();
        let out = rewrite_img_srcs(html, &mut |src| {
            seen.push(src.to_string());
            Some("X".to_string())
        });
        assert_eq!(seen, ["images/a.png", "b.png", "c.png", "d.png"]);
        assert_eq!(
            out,
            concat!(
                r#"<img src="X"> <IMG SRC="X"/> <img alt="a > b" src='X'>"#,
                r#"<img data-src="x.png" src = "X"><imgx src="no"><img alt="src='no'">"#,
            )
        );
        assert_eq!(
            rewrite_img_srcs("a < b <img src=\"x", &mut |_| None),
            "a < b <img src=\"x"
        );
    }
}
