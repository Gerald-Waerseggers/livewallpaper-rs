//! Makes the types of settings that are one of a few choices.

/// Makes an `enum` with a label for each choice. In files the choices have their names in small letters.
macro_rules! choices {
    ($(#[$about:meta])* $name:ident { $($(#[$choice_about:meta])* $choice:ident = $label:literal),+ $(,)? }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name { $($(#[$choice_about])* $choice),+ }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$choice),+];

            /// What the settings window calls it.
            pub fn label(self) -> &'static str {
                match self { $(Self::$choice => $label),+ }
            }
        }

        impl std::str::FromStr for $name {
            type Err = String;

            fn from_str(name: &str) -> std::result::Result<Self, String> {
                use serde::Deserialize;
                use serde::de::IntoDeserializer;
                use serde::de::value::Error;
                Self::deserialize(IntoDeserializer::<Error>::into_deserializer(name)).map_err(|error| error.to_string())
            }
        }
    };
}
