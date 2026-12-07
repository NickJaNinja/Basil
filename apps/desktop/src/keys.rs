//! Native key names → DOM `KeyboardEvent.code`s, the key vocabulary of `basil-core` input and
//! the session keymap. gpui names keys by their unshifted character (`"w"`, `"1"`) or by name
//! (`"space"`, `"escape"`); with a US layout those map one-to-one onto physical key codes.

/// The DOM code for a gpui key name, or `None` for keys Basil doesn't use.
pub fn dom_code(key: &str) -> Option<String> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return match c {
            'a'..='z' => Some(format!("Key{}", c.to_ascii_uppercase())),
            'A'..='Z' => Some(format!("Key{c}")),
            '0'..='9' => Some(format!("Digit{c}")),
            _ => None,
        };
    }
    NAMED
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, code)| code.to_string())
}

/// gpui names for the non-character keys Basil uses, and their DOM codes.
const NAMED: &[(&str, &str)] = &[
    ("space", "Space"),
    ("escape", "Escape"),
    ("enter", "Enter"),
    ("tab", "Tab"),
    ("backspace", "Backspace"),
    ("delete", "Delete"),
    ("left", "ArrowLeft"),
    ("right", "ArrowRight"),
    ("up", "ArrowUp"),
    ("down", "ArrowDown"),
    ("home", "Home"),
    ("end", "End"),
    ("pageup", "PageUp"),
    ("pagedown", "PageDown"),
];

#[cfg(test)]
mod tests {
    use super::{NAMED, dom_code};

    /// The gpui key name for a DOM code: the inverse of [`dom_code`].
    fn native_key(code: &str) -> Option<String> {
        if let Some(rest) = code
            .strip_prefix("Key")
            .or_else(|| code.strip_prefix("Digit"))
        {
            return Some(rest.to_lowercase());
        }
        NAMED
            .iter()
            .find(|(_, c)| *c == code)
            .map(|(name, _)| name.to_string())
    }

    #[test]
    fn maps_navigation_and_action_keys() {
        let code = |k| dom_code(k).unwrap();
        for (key, expected) in [
            ("w", "KeyW"),
            ("a", "KeyA"),
            ("q", "KeyQ"),
            ("r", "KeyR"),
            ("z", "KeyZ"),
            ("V", "KeyV"),
            ("1", "Digit1"),
            ("space", "Space"),
            ("escape", "Escape"),
            ("left", "ArrowLeft"),
        ] {
            assert_eq!(code(key), expected);
        }
        assert_eq!(dom_code("f13"), None);
        assert_eq!(dom_code("é"), None);
        assert_eq!(dom_code(""), None);
    }

    #[test]
    fn codes_match_the_default_bindings() {
        // Every key the session and camera bind by default is reachable from a native key.
        let nav = basil_core::InputBindings::default().keys;
        for code in [
            nav.forward,
            nav.back,
            nav.left,
            nav.right,
            nav.up,
            nav.down,
            nav.turn_left,
            nav.turn_right,
            nav.frame_all,
        ]
        .into_iter()
        .chain(
            basil_session::Keymap::default()
                .bindings
                .into_iter()
                .map(|b| b.key.code),
        ) {
            let key = native_key(&code)
                .unwrap_or_else(|| panic!("no native key produces the bound code {code}"));
            assert_eq!(dom_code(&key).as_deref(), Some(code.as_str()), "key {key}");
        }
    }
}
