//! Rule identity is distinct from token spelling and diagnostic text.

macro_rules! grammar_rules {
    ($($rule:ident => $name:literal,)*) => {
        // A module contract also projects four compiler-defined names.
        // Keep them distinct from productions read from the canonical file.
        grammar_rules!(@variants $($rule => $name,)*
            Program => "Program", ModuleName => "ModuleName",
            ExportDecl => "ExportDecl", RawDecl => "RawDecl",
        );
        impl<'a> Rule<'a> {
            /// Canonical declarations in source order.
            pub const ALL: &'static [Rule<'static>] = &[$(Rule::$rule,)*];
        }
    };
    (@variants $($rule:ident => $name:literal,)*) => {
        /// Every canonical rule has a variant. Only names introduced by
        /// other grammars need to store an owned or borrowed spelling.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
        pub enum RuleName<S> {
            $($rule,)*
            External(S),
        }

        pub type Rule<'a> = RuleName<&'a str>;
        pub type OwnedRule = RuleName<String>;

        impl OwnedRule {
            pub fn from_name(name: &str) -> Self {
                match name {
                    $($name => Self::$rule,)*
                    other => Self::External(other.to_owned()),
                }
            }

            pub fn as_rule(&self) -> Rule<'_> {
                match self {
                    $(Self::$rule => Rule::$rule,)*
                    Self::External(name) => Rule::External(name),
                }
            }

            pub fn as_str(&self) -> &str {
                self.as_rule().as_str()
            }
        }

        impl<'a> Rule<'a> {
            /// Convert a name read from grammar source or serialized metadata.
            pub fn from_name(name: &'a str) -> Self {
                match name {
                    $($name => Self::$rule,)*
                    other => Self::External(other),
                }
            }

            /// Rust identifier for generated parser actions, if this is a built-in rule.
            pub fn rust_variant(self) -> Option<&'static str> {
                match self {
                    $(Self::$rule => Some(stringify!($rule)),)*
                    Self::External(_) => None,
                }
            }

            pub fn as_str(self) -> &'a str {
                match self {
                    $(Self::$rule => $name,)*
                    Self::External(name) => name,
                }
            }
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/rules.rs"));

impl std::fmt::Display for Rule<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::fmt::Display for OwnedRule {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

// The wire format remains a single rule spelling for both kinds of grammar.
impl serde::Serialize for OwnedRule {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for OwnedRule {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = <String as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self::from_name(&name))
    }
}
