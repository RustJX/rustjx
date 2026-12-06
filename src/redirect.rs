use axum::{
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Response},
};

#[derive(Clone, Copy)]
pub enum RedirectKind {
    Temporary,
    Permanent,
    SeeOther,
}

impl RedirectKind {
    fn status(self) -> StatusCode {
        match self {
            Self::Temporary => StatusCode::TEMPORARY_REDIRECT,
            Self::Permanent => StatusCode::PERMANENT_REDIRECT,
            Self::SeeOther => StatusCode::SEE_OTHER,
        }
    }
}

#[derive(Clone)]
enum Segment {
    Literal(String),
    Capture(usize),
}

#[derive(Clone)]
pub(crate) struct Rule {
    segments: Vec<Segment>,
    kind: RedirectKind,
}

impl Rule {
    // Capture indices refer to the raw path so encoded UTF-8 and %2F survive a redirect.
    pub(crate) fn new(source: &str, target: &str, kind: RedirectKind) -> Self {
        assert!(
            target.starts_with('/')
                && !target.starts_with("//")
                && !target.chars().any(char::is_control)
                && !target.contains(['?', '#', '\\']),
            "expected a local destination path"
        );
        let source: Vec<_> = source.split('/').collect();
        let segments = target
            .split('/')
            .map(|part| {
                if part.starts_with('{') && part.ends_with('}') {
                    assert!(
                        !part.starts_with("{*"),
                        "redirect captures must be single segments"
                    );
                    Segment::Capture(
                        source
                            .iter()
                            .position(|key| *key == part)
                            .expect("unknown redirect parameter"),
                    )
                } else {
                    assert!(
                        !part.contains(['{', '}']),
                        "expected a whole-segment parameter"
                    );
                    Segment::Literal(part.to_owned())
                }
            })
            .collect();
        Self { segments, kind }
    }

    pub(crate) fn respond(&self, uri: &Uri, mount: &str) -> Response {
        let path: Vec<_> = uri.path().split('/').collect();
        let mut target = self
            .segments
            .iter()
            .map(|segment| match segment {
                Segment::Literal(part) => part.as_str(),
                Segment::Capture(index) => path[*index],
            })
            .collect::<Vec<_>>()
            .join("/")
            .replace('\\', "%5C");
        target.insert_str(0, mount);
        if let Some(query) = uri.query() {
            target.push('?');
            target.push_str(query);
        }
        (self.kind.status(), [(header::LOCATION, target)]).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_characters_are_rejected_at_registration() {
        for destination in ["/a\tb", "/a\nb", "/a\rb", "/a\u{007f}b"] {
            assert!(
                std::panic::catch_unwind(|| Rule::new("/", destination, RedirectKind::Temporary))
                    .is_err()
            );
        }
    }

    #[test]
    fn see_other_returns_location_and_query() {
        let rule = Rule::new("/submit/{id}", "/done/{id}", RedirectKind::SeeOther);
        let response = rule.respond(&"/submit/42?from=edit".parse().unwrap(), "");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()[header::LOCATION], "/done/42?from=edit");
    }
}
