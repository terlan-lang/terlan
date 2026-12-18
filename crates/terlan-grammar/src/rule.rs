//! Rule identity is distinct from token spelling and diagnostic text.

macro_rules! grammar_rules {
    ($($rule:ident,)*) => {
        /// Every authored rule has a variant. External grammars can introduce
        /// other names at run time, borrowing their original spelling.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
        pub enum Rule<'a> {
            $($rule,)*
            External(&'a str),
        }

        impl<'a> Rule<'a> {
            /// Canonical declarations in source order.
            pub const ALL: &'static [Rule<'static>] = &[$(Rule::$rule,)*];


            /// Convert a name read from grammar source or serialized metadata.
            pub fn from_name(name: &'a str) -> Self {
                match name {
                    $(stringify!($rule) => Self::$rule,)*
                    other => Self::External(other),
                }
            }

            pub fn as_str(self) -> &'a str {
                match self {
                    $(Self::$rule => stringify!($rule),)*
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
