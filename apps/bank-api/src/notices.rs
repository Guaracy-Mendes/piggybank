//! Customer notices in the reader's language (ADR 0003, P6c).
//!
//! `data.customer_messages` still renders the English subject and body. It also returns each notice's `template` code
//! and its `params` (migration 0083). This module renders the subject and body again from the service-kit catalogues
//! (`notification.<TEMPLATE>.*`), localizes the purpose descriptions, and then removes `template` and `params`, so the
//! API keeps its shape. A template the catalogues do not know keeps the database text. The English catalogue matches
//! the SQL text exactly, and the tests check that.
use bank_service_kit::{
    Locale,
    problem::{message, text},
};
use serde_json::Value;

const TEMPLATES: [&str; 5] = [
    "STATEMENT_READY",
    "DATA_REQUEST_COMPLETED",
    "PAYMENT_SENT",
    "RECOVERY_COMPLETED",
    "DEVELOPER_TOKEN_CREATED",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Rewrites `messages[*].subject/body` and `purposes[*].description` for `locale`.
pub fn localize(mut value: Value, locale: Locale) -> Value {
    if let Some(purposes) = value.get_mut("purposes").and_then(Value::as_array_mut) {
        for purpose in purposes {
            let key = format!(
                "notification-purpose.{}",
                purpose.get("code").and_then(Value::as_str).unwrap_or("")
            );
            let localized = message(locale, &key);
            if localized != key {
                purpose["description"] = Value::String(localized);
            }
        }
    }
    if let Some(messages) = value.get_mut("messages").and_then(Value::as_array_mut) {
        for notice in messages {
            if let Some((subject, body)) = render(notice, locale) {
                notice["subject"] = Value::String(subject);
                notice["body"] = Value::String(body);
            }
            if let Some(object) = notice.as_object_mut() {
                object.remove("template");
                object.remove("params");
            }
        }
    }
    value
}

fn render(notice: &Value, locale: Locale) -> Option<(String, String)> {
    let template = notice.get("template")?.as_str()?;
    if !TEMPLATES.contains(&template) {
        return None;
    }
    let param = |name: &str| {
        notice
            .get("params")
            .and_then(|p| p.get(name))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let kind = param("kind");
    let month = month(&param("month"), locale);
    let request = {
        let key = format!("notification.kind.{kind}");
        let localized = message(locale, &key);
        if localized == key {
            kind.to_lowercase()
        } else {
            localized
        }
    };
    let body = match (template, kind.as_str()) {
        ("RECOVERY_COMPLETED", "CREDENTIAL_RESET") => {
            "notification.RECOVERY_COMPLETED.body-credential-reset".to_owned()
        }
        _ => format!("notification.{template}.body"),
    };
    let vars = [
        ("month", month.as_str()),
        ("accountEnding", &param("accountEnding")),
        ("kind", request.as_str()),
    ];
    Some((
        message(locale, &format!("notification.{template}.subject")),
        text(locale, &body, &vars),
    ))
}

/// "November 2026" (PostgreSQL `FMMonth YYYY`) in the reader's language; anything else is left as it is.
fn month(english: &str, locale: Locale) -> String {
    let mut parts = english.split(' ');
    let (Some(name), Some(year), None) = (parts.next(), parts.next(), parts.next()) else {
        return english.to_owned();
    };
    match MONTHS.iter().position(|m| *m == name) {
        Some(index) if year.chars().all(|c| c.is_ascii_digit()) => text(
            locale,
            "month.year",
            &[
                ("month", &message(locale, &format!("month.{}", index + 1))),
                ("year", year),
            ],
        ),
        _ => english.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn notice(template: &str, params: Value) -> Value {
        json!({"purposes": [], "messages": [{"id": "n1", "subject": "db", "body": "db", "template": template, "params": params}]})
    }
    fn first(value: &Value) -> (&str, &str) {
        let m = &value["messages"][0];
        (m["subject"].as_str().unwrap(), m["body"].as_str().unwrap())
    }

    /// The English catalogue reproduces `data.render_notification` (migration 0065) word for word.
    #[test]
    fn english_matches_the_database_text() {
        let cases = [
            (
                "STATEMENT_READY",
                json!({"month": "November 2026", "accountEnding": "4f2a"}),
                "Your statement is ready",
                "Your November 2026 statement for the account ending 4f2a is available. Sign in to Piggybank and open Statements & documents.",
            ),
            (
                "DATA_REQUEST_COMPLETED",
                json!({"kind": "EXPORT"}),
                "Your data request was processed",
                "We finished processing your export request. Sign in to Piggybank to see the outcome.",
            ),
            (
                "PAYMENT_SENT",
                json!({"accountEnding": "9c01"}),
                "A payment left your account",
                "A payment from the account ending 9c01 was posted. Sign in to Piggybank to see the details. If you did not make it, contact support.",
            ),
            (
                "RECOVERY_COMPLETED",
                json!({"kind": "CREDENTIAL_RESET"}),
                "Your devices were signed out",
                "Every session was signed out and you must set a new password at your next sign-in. If you did not ask for this, contact support.",
            ),
            (
                "RECOVERY_COMPLETED",
                json!({"kind": "LOST_DEVICE"}),
                "Your devices were signed out",
                "Every session on every device was signed out. Sign in again on the devices you use. If you did not ask for this, contact support.",
            ),
            (
                "DEVELOPER_TOKEN_CREATED",
                json!({}),
                "A developer access token was created",
                "A read-only developer access token was created for your profile. If this was not you, sign in and revoke it.",
            ),
        ];
        for (template, params, subject, body) in cases {
            let out = localize(notice(template, params), Locale::En);
            assert_eq!(first(&out), (subject, body), "{template}");
        }
    }

    #[test]
    fn subjects_bodies_and_months_follow_the_language() {
        let statement = || {
            notice(
                "STATEMENT_READY",
                json!({"month": "March 2026", "accountEnding": "4f2a"}),
            )
        };
        let pt = localize(statement(), Locale::PtBr);
        assert_eq!(first(&pt).0, "Seu extrato está pronto");
        assert!(
            first(&pt)
                .1
                .starts_with("Seu extrato de março de 2026 da conta com final 4f2a")
        );
        let es = localize(statement(), Locale::EsMx);
        assert!(
            first(&es)
                .1
                .starts_with("Tu estado de cuenta de marzo de 2026")
        );
        let request = localize(
            notice("DATA_REQUEST_COMPLETED", json!({"kind": "DELETION"})),
            Locale::PtBr,
        );
        assert!(first(&request).1.contains("solicitação de exclusão"));
    }

    #[test]
    fn the_api_shape_is_unchanged_and_unknown_templates_keep_the_database_text() {
        let out = localize(notice("SOMETHING_NEW", json!({})), Locale::PtBr);
        assert_eq!(first(&out), ("db", "db"));
        let m = out["messages"][0].as_object().unwrap();
        assert!(!m.contains_key("template") && !m.contains_key("params"));
    }

    #[test]
    fn purpose_descriptions_follow_the_language() {
        let value = json!({"purposes": [
            {"code": "SECURITY", "description": "Sign-in and access changes. Always sent."},
            {"code": "OTHER", "description": "kept"}], "messages": []});
        let en = localize(value.clone(), Locale::En);
        assert_eq!(
            en["purposes"][0]["description"],
            "Sign-in and access changes. Always sent."
        );
        let es = localize(value, Locale::EsMx);
        assert_eq!(
            es["purposes"][0]["description"],
            "Cambios de inicio de sesión y acceso. Siempre se envían."
        );
        assert_eq!(es["purposes"][1]["description"], "kept");
    }

    #[test]
    fn every_template_has_text_in_every_language() {
        for locale in [Locale::PtBr, Locale::En, Locale::EsMx] {
            for template in TEMPLATES {
                for part in ["subject", "body"] {
                    let key = format!("notification.{template}.{part}");
                    assert_ne!(message(locale, &key), key, "{} {key}", locale.tag());
                }
            }
        }
    }
}
