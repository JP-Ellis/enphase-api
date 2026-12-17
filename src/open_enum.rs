//! Crate-private macro for string-valued enums that tolerate unknown values.

/// Define a string-valued enum with an `Other(String)` catch-all.
///
/// The emitted enum derives `Debug, Clone, PartialEq, Eq, Hash` and gets
/// `as_str`, `Display`, `Serialize` and `Deserialize`. An unknown wire value
/// deserializes to `Other` and serializes back unchanged.
#[cfg_attr(
    not(test),
    expect(unused_macros, reason = "first used by response models")
)]
macro_rules! open_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$vmeta:meta])*
                $variant:ident = $wire:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        $vis enum $name {
            $(
                $(#[$vmeta])*
                $variant,
            )+
            /// A value this crate does not know, kept as received.
            Other(String),
        }

        impl $name {
            /// The value as it appears on the wire.
            #[inline]
            #[must_use]
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $wire,)+
                    Self::Other(raw) => raw,
                }
            }
        }

        impl ::core::fmt::Display for $name {
            #[inline]
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::serde::Serialize for $name {
            #[inline]
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: ::serde::Serializer,
            {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            #[inline]
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                let raw = <String as ::serde::Deserialize>::deserialize(deserializer)?;
                Ok(match raw.as_str() {
                    $($wire => Self::$variant,)+
                    _ => Self::Other(raw),
                })
            }
        }
    };
}

#[expect(unused_imports, reason = "first imported by response models")]
pub(crate) use open_enum;

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use pretty_assertions::assert_eq;

    open_enum! {
        enum Colour {
            Red = "red",
        }
    }

    #[rstest]
    #[case::known("red", Colour::Red)]
    #[case::unknown("teal", Colour::Other("teal".to_owned()))]
    fn open_enum_round_trips(#[case] wire: &str, #[case] expected: Colour) {
        let json = serde_json::to_string(wire).expect("string serializes");
        let parsed: Colour = serde_json::from_str(&json).expect("any string deserializes");
        assert_eq!(parsed, expected);
        assert_eq!(parsed.as_str(), wire);
        assert_eq!(parsed.to_string(), wire);
        assert_eq!(serde_json::to_string(&parsed).expect("serializes"), json);
    }
}
