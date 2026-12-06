use std::fmt::Write;
use url::Url;

/// Values are plain text. A more specific layer overrides only fields it sets.
/// Canonical and image URLs may be absolute or relative to the site's public URL.
#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub canonical: Option<String>,
    pub robots: Option<String>,
    pub og_title: Option<String>,
    pub og_description: Option<String>,
    pub og_image: Option<String>,
}

pub(crate) fn public_url_allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(url::Host::Ipv4(ip)) => !ip.is_unspecified(),
            Some(url::Host::Ipv6(ip)) => !ip.is_unspecified(),
            Some(url::Host::Domain(_)) => true,
            None => false,
        }
        && url.username().is_empty()
        && url.password().is_none()
}

impl Metadata {
    pub fn title(text: impl Into<String>) -> Self {
        Self {
            title: Some(text.into()),
            ..Self::default()
        }
    }

    pub(crate) fn inherit(&mut self, next: &Self) {
        for (field, value) in [
            (&mut self.title, &next.title),
            (&mut self.description, &next.description),
            (&mut self.canonical, &next.canonical),
            (&mut self.robots, &next.robots),
            (&mut self.og_title, &next.og_title),
            (&mut self.og_description, &next.og_description),
            (&mut self.og_image, &next.og_image),
        ] {
            if value.is_some() {
                field.clone_from(value);
            }
        }
    }

    pub(crate) fn head(&self, base: &Url) -> String {
        let mut html = String::new();
        if let Some(title) = &self.title {
            write!(html, "<title data-rustjx-head>{}</title>", escape(title)).unwrap();
        }
        let absolute = |value: &str| base.join(value).ok().filter(public_url_allowed);
        let canonical = self.canonical.as_deref().and_then(absolute);
        let image = self.og_image.as_deref().and_then(absolute);
        if let Some(url) = &canonical {
            write!(
                html,
                r#"<link data-rustjx-head rel="canonical" href="{}">"#,
                escape(url.as_str())
            )
            .unwrap();
        }
        for (attr, key, value) in [
            ("name", "description", self.description.as_deref()),
            ("name", "robots", self.robots.as_deref()),
            (
                "property",
                "og:title",
                self.og_title.as_deref().or(self.title.as_deref()),
            ),
            (
                "property",
                "og:description",
                self.og_description
                    .as_deref()
                    .or(self.description.as_deref()),
            ),
            ("property", "og:url", canonical.as_ref().map(Url::as_str)),
            ("property", "og:image", image.as_ref().map(Url::as_str)),
        ] {
            if let Some(text) = value {
                write!(
                    html,
                    r#"<meta data-rustjx-head {attr}="{key}" content="{}">"#,
                    escape(text)
                )
                .unwrap();
            }
        }
        html
    }
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentialed_urls_never_enter_the_document_head() {
        let base = Url::parse("https://user:example@example.test/").unwrap();
        assert!(!public_url_allowed(&base));
        let meta = Metadata {
            canonical: Some("/post".into()),
            og_image: Some("https://user@example.test/image".into()),
            ..Metadata::default()
        };
        assert!(meta.head(&base).is_empty());
    }

    #[test]
    fn escaped_fields_and_absolute_image_survive_inheritance() {
        let mut meta = Metadata {
            og_image: Some("/photo.png".into()),
            ..Metadata::title("Site")
        };
        meta.inherit(&Metadata::title("<Ada> & \"Mars\""));
        let head = meta.head(&Url::parse("https://example.test/").unwrap());
        assert!(
            head.contains("<title data-rustjx-head>&lt;Ada&gt; &amp; &quot;Mars&quot;</title>")
        );
        assert!(head.contains(r#"property="og:image" content="https://example.test/photo.png""#));
    }
}
