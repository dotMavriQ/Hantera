//! Templates read plain data. A view struct with helper methods lists them in `computed!`, and
//! its serialized form carries each method's result as a field of the same name: the template
//! writes `c.sub_left` where Askama wrote `c.sub_left()`.

/// `computed!(CardView { sub_left, blocked });` on a struct that derives
/// `Serialize` with `#[serde(remote = "Self")]`.
#[macro_export]
macro_rules! computed {
    ($t:ty { $($name:ident),* $(,)? }) => {
        impl ::serde::Serialize for $t {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                fn fields<S: ::serde::Serializer>(value: &&$t, serializer: S) -> Result<S::Ok, S::Error> {
                    <$t>::serialize(*value, serializer)
                }
                #[derive(::serde::Serialize)]
                struct Out<'a> {
                    #[serde(flatten, serialize_with = "fields")]
                    base: &'a $t,
                    $($name: ::serde_json::Value,)*
                }
                Out {
                    base: self,
                    $($name: ::serde_json::to_value(self.$name()).map_err(::serde::ser::Error::custom)?,)*
                }
                .serialize(serializer)
            }
        }
    };
}
