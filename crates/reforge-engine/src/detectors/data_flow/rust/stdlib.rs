pub(super) fn is_known_constructor(raw_target: &str) -> bool {
    matches!(
        raw_target,
        "Some"
            | "Ok"
            | "Err"
            | "Option::Some"
            | "Result::Ok"
            | "Result::Err"
            | "Box::new"
            | "Box::from"
            | "Arc::new"
            | "Arc::from"
            | "Arc::clone"
            | "Rc::new"
            | "Rc::from"
            | "Rc::clone"
            | "RefCell::new"
            | "Cell::new"
            | "Mutex::new"
            | "RwLock::new"
            | "Pin::new"
            | "Cow::Owned"
            | "Cow::Borrowed"
            | "Vec::new"
            | "Vec::from"
            | "Vec::default"
            | "Vec::with_capacity"
            | "String::new"
            | "String::default"
            | "PathBuf::new"
            | "PathBuf::default"
            | "OsString::new"
            | "BTreeMap::new"
            | "BTreeMap::from"
            | "BTreeMap::default"
            | "BTreeSet::new"
            | "BTreeSet::from"
            | "BTreeSet::default"
            | "HashMap::new"
            | "HashMap::from"
            | "HashMap::default"
            | "HashSet::new"
            | "HashSet::from"
            | "HashSet::default"
            | "VecDeque::new"
            | "VecDeque::from"
            | "VecDeque::default"
            | "Default::default"
            | "std::default::Default::default"
    )
}

pub(super) fn is_known_conversion_call(raw_target: &str) -> bool {
    matches!(
        raw_target,
        "String::from"
            | "String::from_utf8"
            | "String::from_utf8_lossy"
            | "PathBuf::from"
            | "OsString::from"
            | "Path::new"
            | "From::from"
            | "Into::into"
            | "ToString::to_string"
            | "TryFrom::try_from"
            | "TryInto::try_into"
            | "std::mem::take"
            | "mem::take"
            | "std::mem::replace"
            | "mem::replace"
            | "std::cmp::min"
            | "std::cmp::max"
            | "cmp::min"
            | "cmp::max"
            | "usize::from"
            | "u32::from"
            | "u64::from"
            | "i32::from"
            | "i64::from"
            | "f64::from"
            | "bool::from"
    )
}

pub(super) fn is_known_noop_or_destructor(raw_target: &str) -> bool {
    matches!(
        raw_target,
        "drop" | "std::mem::drop" | "core::mem::drop" | "mem::drop" | "std::mem::forget"
    )
}

pub(super) fn is_known_query_method(method_name: &str) -> bool {
    matches!(
        method_name,
        "len"
            | "is_empty"
            | "is_some"
            | "is_none"
            | "is_ok"
            | "is_err"
            | "contains"
            | "starts_with"
            | "ends_with"
            | "capacity"
            | "count"
            | "eq"
            | "ne"
            | "cmp"
            | "partial_cmp"
    )
}

pub(super) fn is_known_forwarding_method(method_name: &str) -> bool {
    matches!(
        method_name,
        "unwrap"
            | "expect"
            | "unwrap_or"
            | "unwrap_or_default"
            | "as_ref"
            | "as_mut"
            | "as_deref"
            | "as_deref_mut"
            | "borrow"
            | "borrow_mut"
            | "deref"
            | "deref_mut"
            | "clone"
            | "cloned"
            | "copied"
            | "into_inner"
            | "ok"
            | "err"
            | "ok_or"
            | "transpose"
            | "context"
            | "iter"
            | "into_iter"
            | "iter_mut"
            | "collect"
            | "enumerate"
            | "rev"
            | "flatten"
            | "chain"
            | "take"
            | "skip"
            | "peekable"
    )
}

pub(super) fn is_known_conversion_method(method_name: &str) -> bool {
    matches!(
        method_name,
        "into"
            | "to_string"
            | "to_owned"
            | "to_path_buf"
            | "to_lowercase"
            | "to_uppercase"
            | "as_str"
            | "as_bytes"
            | "as_path"
            | "to_vec"
            | "to_os_string"
    )
}
