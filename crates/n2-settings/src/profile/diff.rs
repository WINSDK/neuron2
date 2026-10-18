use crate::profile::Profile;
use crate::profile::model::look_text;
use std::fmt;

/// One field that differs between two profiles.
pub struct Change {
    /// `dpi`, `dpi_stages`, `polling_hz`, `brightness`, `look`, `persist`, or `bind.<button>`.
    pub field: String,
    /// `None` = not set.
    pub from: Option<String>,
    pub to: Option<String>,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unset = "(unset)";
        write!(
            f,
            "{}: {} -> {}",
            self.field,
            self.from.as_deref().unwrap_or(unset),
            self.to.as_deref().unwrap_or(unset)
        )
    }
}

fn stages(s: &[u16]) -> Option<String> {
    (!s.is_empty()).then(|| {
        s.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("/")
    })
}

impl Profile {
    /// What changes going from `self` to `other`, field by field (names are ignored). Empty means
    /// the two profiles do the same thing.
    #[must_use]
    pub fn diff(&self, other: &Profile) -> Vec<Change> {
        let mut out = Vec::new();
        let mut push = |field: &str, from: Option<String>, to: Option<String>| {
            if from != to {
                out.push(Change {
                    field: field.to_string(),
                    from,
                    to,
                });
            }
        };
        push(
            "dpi",
            self.dpi.map(|v| v.to_string()),
            other.dpi.map(|v| v.to_string()),
        );
        push(
            "dpi_stages",
            stages(&self.dpi_stages),
            stages(&other.dpi_stages),
        );
        push(
            "polling_hz",
            self.polling_hz.map(|v| v.to_string()),
            other.polling_hz.map(|v| v.to_string()),
        );
        push(
            "brightness",
            self.brightness.map(|v| v.to_string()),
            other.brightness.map(|v| v.to_string()),
        );
        push(
            "look",
            self.look.as_ref().map(look_text),
            other.look.as_ref().map(look_text),
        );
        // A look with the same summary but different content (names, key maps) still differs.
        if self.look != other.look && out.last().is_none_or(|c| c.field != "look") {
            out.push(Change {
                field: "look".into(),
                from: self.look.as_ref().map(look_text),
                to: other.look.as_ref().map(look_text),
            });
        }
        let empty = crate::bindings::BindingSet::new();
        let a = self.bindings.as_ref().unwrap_or(&empty);
        let b = other.bindings.as_ref().unwrap_or(&empty);
        for c in a.diff(b) {
            use crate::bindings::BindChange as B;
            let (button, from, to) = match c {
                B::Added { button, to } => (button, None, Some(to.to_string())),
                B::Removed { button, was } => (button, Some(was.to_string()), None),
                B::Changed { button, from, to } => {
                    (button, Some(from.to_string()), Some(to.to_string()))
                }
            };
            out.push(Change {
                field: format!("bind.{button}"),
                from,
                to,
            });
        }
        if self.persist != other.persist {
            out.push(Change {
                field: "persist".into(),
                from: Some(self.persist.to_string()),
                to: Some(other.persist.to_string()),
            });
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::profile::model::tests::sample;
    use n2_data::Rgb;

    #[test]
    fn identical_profiles_do_not_differ_even_by_name() {
        let a = sample();
        let mut b = a.clone();
        b.name = "other".into();
        assert!(a.diff(&b).is_empty());
    }

    #[test]
    fn field_changes_are_reported_in_order() {
        let a = sample();
        let mut b = a.clone();
        b.dpi = Some(3200);
        b.polling_hz = None;
        b.persist = false;
        b.bindings
            .as_mut()
            .unwrap()
            .bind(crate::bindings::Button(6), "mouse:left".parse().unwrap());
        let d: Vec<String> = a.diff(&b).iter().map(ToString::to_string).collect();
        assert_eq!(
            d,
            [
                "dpi: 1600 -> 3200",
                "polling_hz: 1000 -> (unset)",
                "bind.6: (unset) -> mouse:left",
                "persist: true -> false"
            ]
        );
    }

    #[test]
    fn look_content_change_with_same_summary_is_seen_once() {
        let a = sample();
        let mut b = a.clone();
        b.look.as_mut().unwrap().name = "renamed".into();
        assert_eq!(a.diff(&b).iter().filter(|c| c.field == "look").count(), 1);
        let mut c = a.clone();
        c.look.as_mut().unwrap().colour = Some(Rgb::new(0, 0, 255));
        assert_eq!(a.diff(&c).iter().filter(|c| c.field == "look").count(), 1);
    }
}
