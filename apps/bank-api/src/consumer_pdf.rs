//! Small, self-contained printable statement. Only immutable native facts enter the document.
//!
//! P6: the labels follow the reader's language (catalogue keys `statement.*` in bank-service-kit); the facts
//! themselves (identifiers, dates, codes and exact minor units) are never translated. Text is encoded with the
//! standard WinAnsi encoding, so Portuguese and Spanish accents print with the built-in Courier font.
use bank_service_kit::{Locale, problem::text as label};
use serde_json::Value;

/// WinAnsi code for characters outside ASCII that the statements can contain (Latin-1 maps to itself).
fn win_ansi(c: char) -> Option<u8> {
    match c {
        '\u{a0}'..='\u{ff}' => Some(c as u32 as u8),
        '€' => Some(0x80),
        '…' => Some(0x85),
        '‘' => Some(0x91),
        '’' => Some(0x92),
        '“' => Some(0x93),
        '”' => Some(0x94),
        '•' => Some(0x95),
        '–' => Some(0x96),
        '—' => Some(0x97),
        _ => None,
    }
}
fn literal(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if matches!(c, '(' | ')' | '\\') {
            out.push('\\');
            out.push(c);
        } else if c.is_ascii_graphic() || c == ' ' {
            out.push(c);
        } else if let Some(code) = win_ansi(c) {
            out.push_str(&format!("\\{code:03o}"));
        } else {
            out.push('?');
        }
    }
    out
}
pub fn statement(document: &Value, locale: Locale) -> Vec<u8> {
    let field = |key: &str| document[key].as_str().unwrap_or("");
    let one = |key: &str, value: &str| label(locale, key, &[("value", value)]);
    let mut lines = vec![
        label(locale, "statement.title", &[]),
        label(locale, "statement.disclaimer", &[]),
        one("statement.account", field("accountId")),
        label(
            locale,
            "statement.period",
            &[("from", field("from")), ("to", field("to"))],
        ),
        one("statement.native", field("id")),
        one("statement.source-digest", field("digest")),
        one("statement.opening", field("openingMinor")),
        one("statement.closing", field("closingMinor")),
        String::new(),
    ];
    if let Some(items) = document["items"].as_array() {
        for item in items {
            lines.push(label(
                locale,
                "statement.item",
                &[
                    ("date", item["date"].as_str().unwrap_or("")),
                    ("kind", item["kind"].as_str().unwrap_or("")),
                    ("amount", item["deltaMinor"].as_str().unwrap_or("")),
                ],
            ));
            lines.push(one(
                "statement.batch",
                item["batchId"].as_str().unwrap_or(""),
            ));
        }
    }
    render(&lines, locale)
}
/// WP-25 period statement version: exact opening, signed movements, closing and linked corrections.
pub fn period_statement(
    document: &Value,
    content_digest: &str,
    superseded_by: Option<&str>,
    locale: Locale,
) -> Vec<u8> {
    let text = |v: &Value| {
        v.as_str()
            .map(String::from)
            .unwrap_or_else(|| v.to_string())
    };
    let d = |key: &str| text(&document[key]);
    let t = |key: &str| text(&document["totals"][key]);
    let one = |key: &str, value: &str| label(locale, key, &[("value", value)]);
    let mut lines = vec![
        label(locale, "statement.period-title", &[]),
        label(locale, "statement.disclaimer", &[]),
        one("statement.account", &d("accountId")),
        label(
            locale,
            "statement.period-utc",
            &[("from", &d("periodStart")), ("to", &d("periodEnd"))],
        ),
        label(
            locale,
            "statement.version",
            &[
                ("version", &d("version")),
                ("reason", &d("reason")),
                ("id", &d("id")),
            ],
        ),
        one("statement.content-digest", content_digest),
        one("statement.snapshot-digest", &d("snapshotDigest")),
        superseded_by
            .map(|s| one("statement.superseded", s))
            .unwrap_or_else(|| label(locale, "statement.current", &[])),
        String::new(),
        one("statement.opening", &d("openingMinor")),
        one("statement.credits", &t("creditsMinor")),
        one("statement.debits", &t("debitsMinor")),
        label(
            locale,
            "statement.fees-interest",
            &[("fees", &t("feesMinor")), ("interest", &t("interestMinor"))],
        ),
        one("statement.closing", &d("closingMinor")),
        String::new(),
    ];
    for item in document["items"].as_array().into_iter().flatten() {
        lines.push(label(
            locale,
            "statement.item",
            &[
                ("date", &text(&item["businessDate"])),
                ("kind", &text(&item["kind"])),
                ("amount", &text(&item["deltaMinor"])),
            ],
        ));
        lines.push(one("statement.batch", &text(&item["batchId"])));
    }
    let linked = document["linkedCorrections"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !linked.is_empty() {
        lines.push(String::new());
        lines.push(label(locale, "statement.linked-heading", &[]));
        for item in linked {
            lines.push(label(
                locale,
                "statement.linked-item",
                &[
                    ("date", &text(&item["businessDate"])),
                    ("amount", &text(&item["deltaMinor"])),
                    ("original", &text(&item["originalBatchId"])),
                ],
            ));
        }
    }
    lines.push(String::new());
    lines.push(label(
        locale,
        "statement.retain",
        &[
            ("date", &text(&document["retention"]["retainUntil"])),
            ("version", &text(&document["retention"]["policyVersion"])),
        ],
    ));
    render(&lines, locale)
}
fn render(lines: &[String], locale: Locale) -> Vec<u8> {
    let pages = lines.chunks(44).collect::<Vec<_>>();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        String::new(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>".into(),
    ];
    let mut kids = Vec::new();
    for (n, page) in pages.iter().enumerate() {
        let id = objects.len() + 1;
        kids.push(format!("{id} 0 R"));
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",id+1));
        let page_label = label(
            locale,
            "statement.page",
            &[
                ("n", &(n + 1).to_string()),
                ("total", &pages.len().to_string()),
            ],
        );
        let mut content = format!(
            "BT /F1 9 Tf 36 756 Td 15 TL ({}) Tj T* ",
            literal(&page_label)
        );
        for line in *page {
            content.push_str(&format!("({}) Tj T* ", literal(line)));
        }
        content.push_str("ET");
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len(),
            content
        ));
    }
    objects[1] = format!(
        "<< /Type /Pages /Count {} /Kids [{}] >>",
        kids.len(),
        kids.join(" ")
    );
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0];
    for (n, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", n + 1, object).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for offset in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            offsets.len(),
            xref
        )
        .as_bytes(),
    );
    out
}
#[cfg(test)]
mod tests {
    #[test]
    fn pdf_retains_every_source_fact_and_escapes_literals() {
        let items=(0..100).map(|i|serde_json::json!({"batchId":format!("native-{i}"),"date":"2026-11-16","kind":"TEST(escaped)","deltaMinor":"-1"})).collect::<Vec<_>>();
        let pdf = super::statement(
            &serde_json::json!({"items":items}),
            bank_service_kit::Locale::En,
        );
        let s = String::from_utf8(pdf).unwrap();
        assert!(s.contains("/Count 5"));
        assert!(s.contains("native-99"));
        assert!(s.contains("TEST\\(escaped\\)"));
        let xref: usize = s
            .split("startxref\n")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(s[xref..].starts_with("xref\n"));
        assert!(s.contains("(Page 1 of 5)"));
    }

    #[test]
    fn pdf_labels_follow_the_language_and_print_accents() {
        use bank_service_kit::Locale;
        let document = serde_json::json!({"accountId":"acc-1","from":"2026-11-01","to":"2026-12-01","items":[]});
        let english = String::from_utf8(super::statement(&document, Locale::En)).unwrap();
        assert!(english.contains("(Period: 2026-11-01 inclusive to 2026-12-01 exclusive)"));
        let portuguese = String::from_utf8(super::statement(&document, Locale::PtBr)).unwrap();
        // "Período" and "Página": í is WinAnsi 0xED (octal 355), the font declares that encoding.
        assert!(
            portuguese.contains(
                "(Per\\355odo: de 2026-11-01 \\(inclusive\\) a 2026-12-01 \\(exclusive\\))"
            )
        );
        assert!(portuguese.contains("(P\\341gina 1 de 1)"));
        assert!(portuguese.contains("/Encoding /WinAnsiEncoding"));
        let spanish = String::from_utf8(super::statement(&document, Locale::EsMx)).unwrap();
        assert!(spanish.contains("(Cuenta: acc-1)"));
    }
}
