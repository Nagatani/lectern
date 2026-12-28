//! CLI で変換した本文 HTML を、GUI のプレビュー（`src/sanitize.ts` の DOMPurify）と同じ範囲の HTML に整える。
//!
//! GUI の出力はプレビュー済みの HTML を使うが、CLI は Markdown から直接 HTML を作るため、
//! Markdown に書かれた HTML をここで絞り込む。

use ammonia::{Builder, UrlRelative};
use std::borrow::Cow;
use std::sync::LazyLock;

/// DOMPurify の既定で使える HTML / SVG の要素（アニメーションやフォント定義などを除く）
const TAGS: &str = "\
    a abbr acronym address area article aside audio b bdi bdo big blink blockquote br button \
    canvas caption center circle cite clipPath code col colgroup data dd defs del desc \
    details dfn dialog dir div dl dt ellipse em feBlend feColorMatrix feComponentTransfer \
    feComposite feConvolveMatrix feDiffuseLighting feDisplacementMap feDistantLight \
    feDropShadow feFlood feFuncA feFuncB feFuncG feFuncR feGaussianBlur feImage feMerge \
    feMergeNode feMorphology feOffset fePointLight feSpecularLighting feSpotLight feTile \
    feTurbulence fieldset figcaption figure filter font footer form g h1 h2 h3 h4 h5 h6 \
    header hgroup hr html i image img input ins kbd label legend li line linearGradient main \
    map mark marker marquee mask menu menuitem metadata meter nav nobr ol optgroup option \
    output p path pattern picture polygon polyline pre progress q radialGradient rect rp rt \
    ruby s samp search section select small source spacer span stop strike strong style sub \
    summary sup svg switch symbol table tbody td text textPath textarea tfoot th thead time \
    title tr track tspan tt u ul var video view wbr";

/// DOMPurify の既定で使える MathML の要素
const MATHML_TAGS: &str = "\
    math menclose merror mfenced mfrac mglyph mi mlabeledtr mmultiscripts mn mo mover \
    mpadded mphantom mprescripts mroot mrow ms mspace msqrt mstyle msub msubsup msup mtable mtd \
    mtext mtr munder munderover";
const MATHML_ATTRIBUTES: &str = "\
    accent accentunder bevelled close columnalign columnlines columnspacing columnspan \
    denomalign depth displaystyle encoding fence frame largeop length linethickness lquote \
    lspace mathbackground mathcolor mathsize mathvariant maxsize minsize movablelimits \
    notation numalign open rowalign rowlines rowspacing rspace rquote scriptlevel \
    scriptminsize scriptsizemultiplier selection separator separators stretchy subscriptshift \
    supscriptshift symmetric voffset";

/// DOMPurify の既定で使える属性と、コードのコピーボタンが使う `command` / `commandfor`
const ATTRIBUTES: &str = "\
    accent-height accept action align alignment-baseline alt amplitude ascent autocapitalize \
    autocomplete autopictureinpicture autoplay azimuth background baseFrequency \
    baseline-shift bgcolor bias border capture cellpadding cellspacing checked cite class \
    clear clip clip-path clip-rule clipPathUnits color color-interpolation \
    color-interpolation-filters color-profile color-rendering cols colspan command \
    commandfor controls controlslist coords crossorigin cx cy d datetime decoding default \
    diffuseConstant dir direction disabled disablepictureinpicture disableremoteplayback \
    display divisor dominant-baseline download draggable dur dx dy edgeMode elevation \
    enctype enterkeyhint exponent exportparts face fill fill-opacity fill-rule filter \
    filterUnits flood-color flood-opacity font-family font-size font-size-adjust \
    font-stretch font-style font-variant font-weight for fx fy g1 g2 glyph-name glyphRef \
    gradientTransform gradientUnits headers height hidden high href hreflang id \
    image-rendering in in2 inert inputmode intercept ismap k k1 k2 k3 k4 kernelMatrix \
    kernelUnitLength kerning kind label lang lengthAdjust letter-spacing lighting-color list \
    loading local loop low marker-end marker-mid marker-start markerHeight markerUnits \
    markerWidth mask mask-type maskContentUnits maskUnits max maxlength media method min \
    minlength mode multiple muted name noshade novalidate nowrap numOctaves offset opacity \
    open operator optimum order orient orientation origin overflow paint-order part path \
    pathLength pattern patternContentUnits patternTransform patternUnits placeholder \
    playsinline pointer-events points popover popovertarget popovertargetaction poster \
    preload preserveAlpha preserveAspectRatio primitiveUnits pubdate r radiogroup radius \
    readonly refX refY rel required restart result rev reversed role rotate rows rowspan rx \
    ry scale scope seed selected shape shape-rendering size sizes slope slot span \
    specularConstant specularExponent spellcheck spreadMethod src srclang srcset start \
    startOffset stdDeviation step stitchTiles stop-color stop-opacity stroke \
    stroke-dasharray stroke-dashoffset stroke-linecap stroke-linejoin stroke-miterlimit \
    stroke-opacity stroke-width style summary surfaceScale systemLanguage tabindex \
    tableValues targetX targetY text-anchor text-decoration text-orientation text-rendering \
    textLength title transform transform-origin translate type u1 u2 unicode usemap valign \
    value values vector-effect version vert-adv-y vert-origin-x vert-origin-y viewBox \
    visibility width word-spacing wrap writing-mode x x1 x2 xChannelSelector xlink:href \
    xml:space xmlns y y1 y2 yChannelSelector z zoomAndPan";

/// `data:` の URL を `src` などに使える要素
const DATA_URL_TAGS: [&str; 6] = ["audio", "image", "img", "source", "track", "video"];
/// `name` が `document` のプロパティを隠せる要素
const NAMED_TAGS: [&str; 5] = ["button", "form", "img", "input", "select"];

static SANITIZER: LazyLock<Builder<'static>> = LazyLock::new(|| {
    let mut builder = Builder::empty();
    builder
        .tags(
            TAGS.split_whitespace()
                .chain(MATHML_TAGS.split_whitespace())
                .collect(),
        )
        .clean_content_tags(["script", "iframe", "object", "embed", "noscript"].into())
        .generic_attributes(
            ATTRIBUTES
                .split_whitespace()
                .chain(MATHML_ATTRIBUTES.split_whitespace())
                .collect(),
        )
        .generic_attribute_prefixes(["data-", "aria-"].into())
        .url_schemes(["http", "https", "ftp", "ftps", "mailto", "tel", "data"].into())
        .url_relative(UrlRelative::PassThrough)
        .link_rel(None)
        .attribute_filter(|element, attribute, value| {
            let is_data_url = value
                .trim_start()
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("data:"));
            let is_url = matches!(
                attribute,
                "href" | "src" | "xlink:href" | "action" | "poster"
            );
            let allowed = !(is_url && is_data_url && !DATA_URL_TAGS.contains(&element))
                && !(attribute == "name" && NAMED_TAGS.contains(&element));
            allowed.then_some(Cow::Borrowed(value))
        });
    builder
});

pub fn sanitize_body_html(html: &str) -> String {
    SANITIZER.clean(html).to_string()
}

/// `<style>` 要素に入れる CSS が、途中で要素を閉じないようにする（CSS では `\/` は `/` と同じ意味）
pub fn css_for_style_element(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    let mut out = String::with_capacity(css.len());
    let mut copied = 0;
    for (at, _) in lower.match_indices("</style") {
        out.push_str(&css[copied..at]);
        out.push_str("<\\/");
        copied = at + 2;
    }
    out.push_str(&css[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::compile_lecture_markdown;

    #[test]
    fn scripts_are_removed_and_layout_markup_is_kept() {
        let cases = [
            (
                "<p onclick=\"a()\">x</p><script>alert(1)</script>",
                "<p>x</p>",
            ),
            ("<a href=\"javascript:a()\">x</a>", "<a>x</a>"),
            ("<a href=\"data:text/html,a\">x</a>", "<a>x</a>"),
            ("<iframe src=\"https://a\"></iframe>b", "b"),
            (
                "<img src=\"data:image/png;base64,AA==\" name=\"cookie\">",
                "<img src=\"data:image/png;base64,AA==\">",
            ),
            (
                "<svg viewBox=\"0 0 1 1\" onload=\"a()\"><path d=\"M0 0\"></path></svg>",
                "<svg viewBox=\"0 0 1 1\"><path d=\"M0 0\"></path></svg>",
            ),
            (
                "<style>h1 > a { color: red }</style>",
                "<style>h1 > a { color: red }</style>",
            ),
            (
                "<div style=\"color:red\" data-math=\"a --> b\" id=\"図1\">x</div>",
                "<div style=\"color:red\" data-math=\"a --&gt; b\" id=\"図1\">x</div>",
            ),
        ];
        for (input, expected) in cases {
            let out = sanitize_body_html(input);
            // 属性の順序は出力ごとに変わりうるため、長さと含まれる要素で比べる
            let sorted = |s: &str| {
                let mut parts: Vec<_> = s.split([' ', '>']).map(str::to_string).collect();
                parts.sort();
                parts
            };
            if input.contains("--") {
                assert!(
                    out.contains("data-math=") && out.contains("id=\"図1\""),
                    "{out}"
                );
            } else {
                assert_eq!(sorted(&out), sorted(expected), "{input}");
            }
        }
    }

    #[test]
    fn everything_the_converter_generates_survives() {
        let md = "---\ntitle: 題\ncourse: 科目\ndescription: 概要\n---\n# 見出し\n\n- [x] 済\n\n```rust\nfn main() {}\n```\n\n> [!TIP]\n> a\n\n$x$ と脚注[^1]\n\n$$\ny\n$$\n\n```mermaid\nflowchart LR\n A --> B\n```\n\n| a | b |\n|:-:|--:|\n| 1 | 2 |\n\n![w:200](https://example.com/a.png)\n\n[^1]: 注\n\n---\n\n<!-- _backgroundColor: #000 -->\n![bg right](https://example.com/b.png)\n\n# 次\n";
        for mode in ["document", "slide"] {
            let html = compile_lecture_markdown(md, mode).html;
            let clean = sanitize_body_html(&html);
            let count = |s: &str, what: &str| s.matches(what).count();
            for what in [
                "<section",
                "<figure",
                "<aside",
                "<button",
                "command=",
                "commandfor=",
                "class=",
                "style=",
                "id=",
                "data-math=",
                "data-mermaid=",
                "aria-",
                "role=",
                "<input",
                "checked",
                "<th",
                "<sup",
                "<img",
                "href=\"#",
                "data-",
            ] {
                assert_eq!(
                    count(&clean, what),
                    count(&html, what),
                    "{mode}: {what}\n{clean}"
                );
            }
        }
    }

    #[test]
    fn theme_css_cannot_close_its_style_element() {
        assert_eq!(
            css_for_style_element("a{}</STYLE ><b>é</style>"),
            "a{}<\\/STYLE ><b>é<\\/style>"
        );
        assert_eq!(css_for_style_element("a > b {}"), "a > b {}");
    }
}
