//! Locale negotiation. Brazilian Portuguese is the default; English and Mexican Spanish are supported.
use axum::http::{HeaderMap, header::ACCEPT_LANGUAGE};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Locale {
    #[default]
    PtBr,
    En,
    EsMx,
}

impl Locale {
    pub const ALL: [Locale; 3] = [Locale::PtBr, Locale::En, Locale::EsMx];

    /// BCP 47 tag, as used in catalogues, `Content-Language` and front-end resources.
    pub fn tag(self) -> &'static str {
        match self {
            Locale::PtBr => "pt-BR",
            Locale::En => "en",
            Locale::EsMx => "es-MX",
        }
    }

    /// Maps a single language range to a supported locale. Any Portuguese goes to pt-BR, any Spanish to es-MX and
    /// any English to en; other languages are unsupported.
    pub fn from_range(range: &str) -> Option<Locale> {
        let primary = range
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match primary.as_str() {
            "pt" => Some(Locale::PtBr),
            "en" => Some(Locale::En),
            "es" => Some(Locale::EsMx),
            _ => None,
        }
    }

    /// Picks the highest-weighted supported language from an `Accept-Language` value (RFC 9110 §12.5.4).
    /// Ties keep header order; `q=0` entries are excluded; `*` or nothing supported yields the default (pt-BR).
    pub fn negotiate(header: Option<&str>) -> Locale {
        let Some(header) = header else {
            return Locale::default();
        };
        let mut best: Option<(u16, Locale)> = None;
        for part in header.split(',') {
            let mut pieces = part.split(';');
            let range = pieces.next().unwrap_or("").trim();
            let weight = pieces
                .find_map(|p| p.trim().strip_prefix("q="))
                .map(parse_weight)
                .unwrap_or(1000);
            if weight == 0 {
                continue;
            }
            if let Some(locale) = Locale::from_range(range)
                && best.is_none_or(|(w, _)| weight > w)
            {
                best = Some((weight, locale));
            }
        }
        best.map(|(_, l)| l).unwrap_or_default()
    }

    pub fn from_headers(headers: &HeaderMap) -> Locale {
        Locale::negotiate(
            headers
                .get(ACCEPT_LANGUAGE)
                .and_then(|value| value.to_str().ok()),
        )
    }
}

/// Weight in thousandths (q=0.5 -> 500); malformed weights count as 0 (excluded).
fn parse_weight(raw: &str) -> u16 {
    let raw = raw.trim();
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    match whole {
        "1" if fraction.chars().all(|c| c == '0') => 1000,
        "0" => {
            let digits: String = fraction.chars().take(3).collect();
            if digits.chars().all(|c| c.is_ascii_digit()) {
                format!("{digits:0<3}").parse().unwrap_or(0)
            } else {
                0
            }
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::Locale;

    #[test]
    fn defaults_to_brazilian_portuguese() {
        assert_eq!(Locale::negotiate(None), Locale::PtBr);
        assert_eq!(Locale::negotiate(Some("")), Locale::PtBr);
        assert_eq!(Locale::negotiate(Some("*")), Locale::PtBr);
        assert_eq!(Locale::negotiate(Some("fr-FR, de;q=0.9")), Locale::PtBr);
    }

    #[test]
    fn maps_regional_variants_to_supported_locales() {
        assert_eq!(Locale::negotiate(Some("pt-PT")), Locale::PtBr);
        assert_eq!(Locale::negotiate(Some("es-ES")), Locale::EsMx);
        assert_eq!(Locale::negotiate(Some("en-GB")), Locale::En);
        assert_eq!(Locale::negotiate(Some("es_MX")), Locale::EsMx);
    }

    #[test]
    fn honours_weights_and_exclusions() {
        assert_eq!(
            Locale::negotiate(Some("en;q=0.4, es-MX;q=0.8, pt-BR;q=0.6")),
            Locale::EsMx
        );
        assert_eq!(Locale::negotiate(Some("en;q=0, es")), Locale::EsMx);
        assert_eq!(Locale::negotiate(Some("en, es")), Locale::En);
        assert_eq!(Locale::negotiate(Some("en;q=abc, es;q=0.1")), Locale::EsMx);
        assert_eq!(
            Locale::negotiate(Some("en;q=1.000, pt;q=0.999")),
            Locale::En
        );
    }

    #[test]
    fn tags_are_bcp47() {
        let tags: Vec<_> = Locale::ALL.iter().map(|l| l.tag()).collect();
        assert_eq!(tags, ["pt-BR", "en", "es-MX"]);
    }
}
