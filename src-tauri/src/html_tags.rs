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

/// `from` 以降の、名前が `names` のいずれか（小文字で指定）に一致する開始タグ
fn next_tag<'n>(html: &str, from: usize, names: &[&'n str]) -> Option<(&'n str, Range<usize>)> {
    let bytes = html.as_bytes();
    let mut i = from;
    while let Some(rel) = html[i..].find('<') {
        let start = i + rel;
        let name_end = start
            + 1
            + bytes[start + 1..]
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
                .count();
        let is_tag = bytes
            .get(name_end)
            .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'));
        if let Some(name) = names
            .iter()
            .find(|name| is_tag && html[start + 1..name_end].eq_ignore_ascii_case(name))
        {
            return Some((name, start..tag_end(html, start)?));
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

/// HTML 中の指定した要素・属性の値を順に渡し、`Some` が返れば書き換える。
/// `targets` は（要素名, 属性名）を小文字で並べる。`f` には要素名・属性名・値を渡す
pub(crate) fn rewrite_attrs(
    html: &str,
    targets: &[(&str, &str)],
    f: &mut dyn FnMut(&str, &str, &str) -> Option<String>,
) -> String {
    let names: Vec<&str> = targets.iter().map(|(tag, _)| *tag).collect();
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some((name, tag)) = next_tag(html, from, &names) {
        from = tag.end;
        let mut found: Vec<_> = targets
            .iter()
            .filter(|(tag_name, _)| *tag_name == name)
            .filter_map(|(_, attr)| {
                attr_value(&html[tag.clone()], attr).map(|(v, quoted)| (v.start, v, quoted, *attr))
            })
            .collect();
        found.sort_by_key(|(start, ..)| *start);
        for (_, value, quoted, attr) in found {
            let value = tag.start + value.start..tag.start + value.end;
            if let Some(new_value) = f(name, attr, html[value.clone()].trim()) {
                out.push_str(&html[copied..value.start]);
                let quote = if quoted { "" } else { "\"" };
                out.push_str(quote);
                out.push_str(&new_value);
                out.push_str(quote);
                copied = value.end;
            }
        }
    }
    out.push_str(&html[copied..]);
    out
}

/// HTML 中のすべての `<img>` の `src` の値を順に渡し、`Some` が返れば書き換える
pub(crate) fn rewrite_img_srcs(html: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    rewrite_attrs(html, &[("img", "src")], &mut |_, _, value| f(value))
}

/// `srcset` の各候補の URL を順に渡し、`Some` が返れば書き換える
pub(crate) fn rewrite_srcset(srcset: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut candidates = Vec::new();
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            return candidates.join(", ");
        }
        let url_end = rest
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let token = &rest[..url_end];
        let url = token.trim_end_matches(',');
        rest = &rest[url_end..];
        let descriptor = if url.len() < token.len() {
            ""
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            let descriptor = rest[..end].trim();
            rest = &rest[end..];
            descriptor
        };
        let url = f(url).unwrap_or_else(|| url.to_string());
        candidates.push(format!("{url} {descriptor}").trim_end().to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_every_srcset_candidate() {
        let mut upper = |url: &str| Some(url.to_uppercase());
        assert_eq!(
            rewrite_srcset(" a.png 1x,b.png 2x , c,d.png , e.png", &mut upper),
            "A.PNG 1x, B.PNG 2x, C,D.PNG, E.PNG"
        );
        assert_eq!(
            rewrite_srcset("data:image/png;base64,AA== 2x", &mut |_| None),
            "data:image/png;base64,AA== 2x"
        );
    }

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
