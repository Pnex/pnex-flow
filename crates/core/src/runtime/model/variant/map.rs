use std::borrow::Cow;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use super::*;

type Map = indexmap::IndexMap<String, Variant>;

/// An object keeps the insertion order of its keys, like a JavaScript object.
///
/// Copy on write: a clone shares the entries, and the first change to one of the clones copies that
/// level only. A message is cloned at each fan-out, and `msg.req` of an `http in` node holds the
/// whole request body, which Node-RED keeps by reference in `cloneMessage`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VariantObjectMap(Arc<Map>);

impl VariantObjectMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Map::with_capacity(capacity).into()
    }
}

impl Deref for VariantObjectMap {
    type Target = Map;

    fn deref(&self) -> &Map {
        &self.0
    }
}

impl DerefMut for VariantObjectMap {
    fn deref_mut(&mut self) -> &mut Map {
        Arc::make_mut(&mut self.0)
    }
}

impl From<Map> for VariantObjectMap {
    fn from(map: Map) -> Self {
        Self(Arc::new(map))
    }
}

impl<const N: usize> From<[(String, Variant); N]> for VariantObjectMap {
    fn from(entries: [(String, Variant); N]) -> Self {
        Map::from(entries).into()
    }
}

impl FromIterator<(String, Variant)> for VariantObjectMap {
    fn from_iter<T: IntoIterator<Item = (String, Variant)>>(iter: T) -> Self {
        Map::from_iter(iter).into()
    }
}

impl Extend<(String, Variant)> for VariantObjectMap {
    fn extend<T: IntoIterator<Item = (String, Variant)>>(&mut self, iter: T) {
        Map::extend(self, iter)
    }
}

impl IntoIterator for VariantObjectMap {
    type Item = (String, Variant);
    type IntoIter = indexmap::map::IntoIter<String, Variant>;

    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.0).into_iter()
    }
}

impl<'a> IntoIterator for &'a VariantObjectMap {
    type Item = (&'a String, &'a Variant);
    type IntoIter = indexmap::map::Iter<'a, String, Variant>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a mut VariantObjectMap {
    type Item = (&'a String, &'a mut Variant);
    type IntoIter = indexmap::map::IterMut<'a, String, Variant>;

    fn into_iter(self) -> Self::IntoIter {
        Arc::make_mut(&mut self.0).iter_mut()
    }
}

impl serde::Serialize for VariantObjectMap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for VariantObjectMap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Map::deserialize(deserializer).map(Self::from)
    }
}

pub trait VariantObject {
    fn contains_property(&self, prop: &str) -> bool;
    fn get_property(&self, prop: &str) -> Option<&Variant>;
    fn get_property_mut(&mut self, prop: &str) -> Option<&mut Variant>;
    fn get_nav_property(&self, expr: &str, eval_env: &[PropexEnv]) -> Option<&Variant>;
    fn get_nav_property_mut(&mut self, expr: &str, eval_env: &[PropexEnv]) -> Option<&mut Variant>;
    fn set_property(&mut self, prop: String, value: Variant);
    fn set_nav_property(
        &mut self,
        expr: &str,
        value: Variant,
        eval_env: &[PropexEnv],
        create_missing: bool,
    ) -> crate::Result<()>;

    fn get_segs_property(&self, segs: &[PropexSegment]) -> Option<&Variant>;
    fn get_segs_property_mut(&mut self, segs: &[PropexSegment]) -> Option<&mut Variant>;

    fn expand_segs_property(&self, segs: &mut [PropexSegment], eval_env: &[PropexEnv]) -> crate::Result<()>;

    fn remove_property(&mut self, prop: &str) -> Option<Variant>;
    fn remove_nav_property(&mut self, expr: &str, eval_env: &[PropexEnv]) -> Option<Variant>;
    fn remove_segs_property(&mut self, segs: &[PropexSegment]) -> Option<Variant>;
}

impl VariantObject for VariantObjectMap {
    fn contains_property(&self, prop: &str) -> bool {
        self.contains_key(prop)
    }

    fn get_property(&self, prop: &str) -> Option<&Variant> {
        self.get(prop)
    }

    fn get_property_mut(&mut self, prop: &str) -> Option<&mut Variant> {
        self.get_mut(prop)
    }

    /// Get the value of a navigation property
    ///
    /// The first level of the property expression for 'msg' must be a string, which means it must be
    /// `msg[msg.topic]` `msg['aaa']` or `msg.aaa`, and not `msg[12]`
    fn get_nav_property(&self, expr: &str, eval_env: &[PropexEnv]) -> Option<&Variant> {
        let mut segs = propex::parse(expr).ok()?;
        self.expand_segs_property(&mut segs, eval_env).ok()?;
        self.get_segs_property(&segs)
    }

    fn get_nav_property_mut(&mut self, expr: &str, eval_env: &[PropexEnv]) -> Option<&mut Variant> {
        let mut segs = propex::parse(expr).ok()?;
        self.expand_segs_property(&mut segs, eval_env).ok()?;
        self.get_segs_property_mut(&segs)
    }

    /// Set the value of a direct property.
    fn set_property(&mut self, prop: String, value: Variant) {
        let _ = self.insert(prop, value);
    }

    /// Set the value of a navigation property.
    fn set_nav_property(
        &mut self,
        expr: &str,
        value: Variant,
        eval_env: &[PropexEnv],
        create_missing: bool,
    ) -> crate::Result<()> {
        if expr.is_empty() {
            return Err(crate::PnexFlowError::BadArgument("expr"))
                .with_context(|| "The argument expr cannot be empty".to_owned());
        }

        let mut segs = propex::parse(expr).map_err(|_| crate::PnexFlowError::BadArgument("expr"))?;
        self.expand_segs_property(&mut segs, eval_env)?;
        super::check_property_keys(&segs)?;

        let first_prop_name = match segs.first() {
            Some(PropexSegment::Property(name)) => name,
            _ => {
                return Err(crate::PnexFlowError::BadArgument("expr"))
                    .with_context(|| format!("The first property to access must be a string, but got '{expr}'"));
            }
        };

        // If create_missing is true and first_prop doesn't exist, we should create it here.
        let first_prop = match (self.get_property_mut(first_prop_name), create_missing, segs.len()) {
            (Some(prop), _, _) => prop,
            (None, true, 1) => {
                // Only one level of the property
                self.insert(expr.into(), value);
                return Ok(());
            }
            (None, true, _) => {
                let next_seg = segs.get(1);
                let var = match next_seg {
                    // the next level property is an object
                    Some(PropexSegment::Property(_)) => Variant::empty_object(),
                    Some(PropexSegment::Index(_)) => Variant::empty_array(),
                    _ => {
                        return Err(crate::PnexFlowError::BadArgument("expr"))
                            .with_context(|| format!("Not allowed to set first property: '{first_prop_name}'"));
                    }
                };
                self.insert(first_prop_name.to_string(), var);
                self.get_property_mut(first_prop_name).unwrap()
            }
            (None, _, _) => {
                return Err(crate::PnexFlowError::BadArgument("expr"))
                    .with_context(|| format!("Failed to set first property: '{first_prop_name}'"));
            }
        };

        if segs.len() == 1 {
            *first_prop = value;
            return Ok(());
        }

        match first_prop.get_segs_mut(&segs[1..]) {
            Some(pv) => {
                *pv = value;
                Ok(())
            }
            None if create_missing => first_prop.set_segs_property(&segs[1..], value, true),
            None => Err(crate::PnexFlowError::InvalidOperation(
                "Unable to set property: missing intermediate segments".into(),
            )
            .into()),
        }
    }

    fn get_segs_property(&self, segs: &[PropexSegment]) -> Option<&Variant> {
        match segs {
            [PropexSegment::Property(first_prop_name)] => self.get(first_prop_name.as_ref()),
            [PropexSegment::Property(first_prop_name), rest @ ..] => self.get(first_prop_name.as_ref())?.get_segs(rest),
            _ => None,
        }
    }

    fn get_segs_property_mut(&mut self, segs: &[PropexSegment]) -> Option<&mut Variant> {
        match segs {
            [PropexSegment::Property(first_prop_name)] => self.get_property_mut(first_prop_name),
            [PropexSegment::Property(first_prop_name), rest @ ..] => {
                self.get_property_mut(first_prop_name)?.get_segs_mut(rest)
            }
            _ => None,
        }
    }

    fn expand_segs_property(&self, segs: &mut [PropexSegment], eval_env: &[PropexEnv]) -> crate::Result<()> {
        for seg in segs.iter_mut() {
            if let PropexSegment::Nested(nested_segs) = seg {
                let nested_var = match nested_segs.first() {
                    Some(PropexSegment::Property(s)) => eval_env.find_seg(s).and_then(|x| match x {
                        PropexEnv::ThisRef(_) => Some(self),
                        PropexEnv::ExtRef(_, _) => None,
                    }),
                    // Recursion is not supported
                    _ => return Err(PnexFlowError::OutOfRange.into()),
                };
                if let Some(nested_var) = nested_var {
                    *seg = match nested_var.get_segs_property(&nested_segs[1..]).ok_or(PnexFlowError::OutOfRange)? {
                        Variant::String(str_index) => PropexSegment::Property(Cow::Owned(str_index.clone())),
                        Variant::Number(num_index)
                            if (num_index.is_u64() || num_index.is_i64()) && num_index.as_u64() >= Some(0) =>
                        {
                            PropexSegment::Index(num_index.as_u64().unwrap() as usize)
                        }
                        _ => return Err(PnexFlowError::OutOfRange.into()), // We cannot found the nested property
                    };
                } else {
                    return Err(PnexFlowError::OutOfRange.into());
                }
            }
        }
        Ok(())
    }

    fn remove_property(&mut self, prop: &str) -> Option<Variant> {
        self.shift_remove(prop)
    }

    /// Remove the value of a navigation property.
    fn remove_nav_property(&mut self, expr: &str, eval_env: &[PropexEnv]) -> Option<Variant> {
        // Return None if the expression is empty.
        if expr.is_empty() {
            return None;
        }

        // Parse the expression into segments.
        // TODO nested
        let mut path = propex::parse(expr).ok()?;
        self.expand_segs_property(&mut path, eval_env).ok()?;

        self.remove_segs_property(&path)
    }

    fn remove_segs_property(&mut self, segs: &[PropexSegment]) -> Option<Variant> {
        // Return None if the expression is empty or has a key that no write accepts.
        if segs.is_empty() || super::check_property_keys(segs).is_err() {
            return None;
        }
        // Handle the parsed segments.
        match segs {
            // If there's only one segment, remove the property directly.
            [PropexSegment::Property(first_prop_name)] => self.shift_remove(first_prop_name.as_ref()),

            // If there are multiple segments, navigate through the nested structure.
            [PropexSegment::Property(first_prop_name), rest @ ..] => {
                // Get the mutable reference to the navigation property.
                let prop_tail = self.get_mut(first_prop_name.as_ref())?.get_segs_mut(&rest[..rest.len() - 1])?;

                // Remove the value based on the type of the last segment.
                match (prop_tail, segs.last()?) {
                    (Variant::Object(tail_map), PropexSegment::Property(tail_seg)) => {
                        tail_map.shift_remove(tail_seg.as_ref())
                    }
                    (Variant::Object(tail_map), PropexSegment::Index(tail_index)) => {
                        tail_map.shift_remove(tail_index.to_string().as_str())
                    }
                    // `Vec::remove` panics on a missing index.
                    (Variant::Array(tail_arr), PropexSegment::Index(tail_index)) => {
                        (*tail_index < tail_arr.len()).then(|| tail_arr.remove(*tail_index))
                    }
                    _ => None,
                }
            }

            // If the segments don't match the expected pattern, return None.
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_the_keys_of_a_javascript_prototype() {
        let mut root = Variant::from(serde_json::json!({"a": {}, "k": "__proto__"}));
        let before = root.clone();
        for path in ["__proto__", "__proto__.x", "a.__proto__.x", "a['__proto__'].x", "a.constructor", "a.prototype.x"]
        {
            assert!(root.set_nav(path, 1.into(), true, &[]).is_err(), "{path}");
            assert!(root.as_object_mut().unwrap().set_nav_property(path, 1.into(), &[], true).is_err(), "{path}");
        }
        assert!(root.set_nav("a[msg.k].x", 1.into(), true, &[PropexEnv::ThisRef("msg")]).is_err());
        assert_eq!(root, before);
    }

    #[test]
    fn test_remove_nav_property() {
        let mut obj1 = Variant::from([
            ("value1", Variant::from(123)),
            ("value2", Variant::from(123.0)),
            (
                "value3",
                Variant::from([
                    ("aaa", Variant::from(333)),
                    ("bbb", Variant::from(444)),
                    ("ccc", Variant::from(555)),
                    ("ddd", Variant::from(999)),
                ]),
            ),
            ("value4", Variant::Array(vec!["foo".into(), "foobar".into(), "bar".into()])),
        ])
        .as_object()
        .cloned()
        .unwrap();

        assert!(obj1.get("value3").unwrap().as_object().unwrap().contains_key("aaa"));
        let _ = obj1.remove_nav_property("value3.aaa", &[]).unwrap();
        assert!(!obj1.get("value3").unwrap().as_object().unwrap().contains_key("aaa"));

        assert!(obj1.get("value4").unwrap().as_array().unwrap().contains(&Variant::String("foobar".into())));
        assert_eq!(obj1.get("value4").unwrap().as_array().unwrap().len(), 3);
        let _ = obj1.remove_nav_property("value4[1]", &[]).unwrap();
        assert!(!obj1.get("value4").unwrap().as_array().unwrap().contains(&Variant::String("foobar".into())));
        assert_eq!(obj1.get("value4").unwrap().as_array().unwrap().len(), 2);

        // An index out of the array removes nothing.
        assert_eq!(obj1.remove_nav_property("value4[2]", &[]), None);
        assert_eq!(obj1.get("value4").unwrap().as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_clone_shares_the_entries_until_one_side_changes() {
        let body = Variant::Array(vec![Variant::from(1); 1000]);
        let mut original =
            VariantObjectMap::from([("req".to_owned(), Variant::Object([("body".to_owned(), body)].into()))]);
        let mut copy = original.clone();
        assert!(Arc::ptr_eq(&original.0, &copy.0));

        // A new property on the copy: the original does not see it, and both still share `req`.
        copy.insert("payload".into(), Variant::from(2));
        assert!(!original.contains_key("payload"));
        let (Variant::Object(a), Variant::Object(b)) = (&original["req"], &copy["req"]) else { panic!("objects") };
        assert!(Arc::ptr_eq(&a.0, &b.0));

        // A nested change stays on its side too.
        original.set_nav_property("req.body", Variant::Null, &[], false).unwrap();
        assert!(
            matches!(&copy["req"], Variant::Object(req) if matches!(&req["body"], Variant::Array(v) if v.len() == 1000))
        );
    }
}
