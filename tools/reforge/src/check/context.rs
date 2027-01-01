use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;

use anyhow::Result;
use reforge_engine::api::{Config, syntax::ParsedSource};

use super::git_diff::{ChangedFile, DiffScope};

#[derive(Default)]
pub(super) struct ParsedSourceCache {
    target: RefCell<HashMap<String, Option<Rc<ParsedSource>>>>,
    base: RefCell<HashMap<String, Option<Rc<ParsedSource>>>>,
}

impl ParsedSourceCache {
    fn get_or_parse(
        cache: &RefCell<HashMap<String, Option<Rc<ParsedSource>>>>,
        key: &str,
        load_source: impl FnOnce() -> Result<Option<String>>,
    ) -> Result<Option<Rc<ParsedSource>>> {
        if let Some(cached) = cache.borrow().get(key) {
            return Ok(cached.clone());
        }
        let parsed = load_source()?
            .and_then(|src| ParsedSource::parse(Path::new(key), &src))
            .map(Rc::new);
        cache.borrow_mut().insert(key.to_string(), parsed.clone());
        Ok(parsed)
    }

    pub(super) fn target(
        &self,
        scope: &DiffScope,
        root: &Path,
        rel_path: &str,
    ) -> Result<Option<Rc<ParsedSource>>> {
        Self::get_or_parse(&self.target, rel_path, || {
            scope.read_target_file_or_disk(root, rel_path)
        })
    }

    pub(super) fn existing_target(
        &self,
        scope: &DiffScope,
        root: &Path,
        file: &ChangedFile,
    ) -> Result<Option<Rc<ParsedSource>>> {
        if file.is_deleted {
            Ok(None)
        } else {
            self.target(scope, root, &file.path)
        }
    }

    pub(super) fn existing_base(
        &self,
        scope: &DiffScope,
        file: &ChangedFile,
    ) -> Result<Option<Rc<ParsedSource>>> {
        if file.is_new {
            return Ok(None);
        }
        let key = file.rename_source_path().unwrap_or(&file.path);
        Self::get_or_parse(&self.base, key, || scope.read_base_file_for(file))
    }
}

pub(super) struct CheckEvalContext<'a> {
    pub(super) root: &'a Path,
    pub(super) config_path: Option<&'a Path>,
    pub(super) config: &'a Config,
    pub(super) scope: &'a DiffScope,
    pub(super) selected_rules: &'a [String],
    pub(super) allow_config_changes: bool,
    excluded_paths: BTreeSet<String>,
    parsed: ParsedSourceCache,
}

impl<'a> CheckEvalContext<'a> {
    pub(super) fn new(
        root: &'a Path,
        config_path: Option<&'a Path>,
        config: &'a Config,
        scope: &'a DiffScope,
        selected_rules: &'a [String],
        allow_config_changes: bool,
    ) -> Result<Self> {
        let all_paths: Vec<String> = scope
            .files
            .values()
            .flat_map(|file| {
                std::iter::once(file.path.clone()).chain(file.renamed_from.iter().cloned())
            })
            .collect();
        let excluded_paths = config.scope_excluded_relative_paths(&all_paths)?;
        Ok(Self {
            root,
            config_path,
            config,
            scope,
            selected_rules,
            allow_config_changes,
            excluded_paths,
            parsed: ParsedSourceCache::default(),
        })
    }

    pub(super) fn is_excluded(&self, rel_path: &str) -> bool {
        self.excluded_paths.contains(rel_path)
    }

    pub(super) fn parsed(&self) -> &ParsedSourceCache {
        &self.parsed
    }

    pub(super) fn existing_target_parsed(
        &self,
        file: &ChangedFile,
    ) -> Result<Option<Rc<ParsedSource>>> {
        self.parsed.existing_target(self.scope, self.root, file)
    }

    pub(super) fn existing_base_parsed(
        &self,
        file: &ChangedFile,
    ) -> Result<Option<Rc<ParsedSource>>> {
        self.parsed.existing_base(self.scope, file)
    }
}
