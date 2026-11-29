//! In-place edits of an HTML file (preview inspect and text edits, spec
//! 1.2): one read-modify-write under the version lock, recorded as a
//! manual version.

use crate::comment_pages::{Around, SlideFollow};
use crate::error::{Result, StoreError};
use crate::files;
use crate::paths::{as_on_disk, validate_project_path};
use crate::store::{Store, manual, record_or_put_back, utf8};
use crate::versions::{self, NewVersion};
use od_contracts::{FileVersion, ProjectFile, PromptSource, VersionSource};

impl Store {
    /// The page `name` as [`Self::edit_html_tracked`] reads it: the same
    /// file (spelled as on disk) and the same bytes, so a tag taken here
    /// is the one an edit compares with.
    ///
    /// # Errors
    /// Project, path and I/O errors.
    pub fn read_page(&self, project_id: &str, name: &str) -> Result<(ProjectFile, Vec<u8>)> {
        let root = self.root_for(project_id)?;
        let safe = as_on_disk(&root.dir, &validate_project_path(name)?);
        files::read_file(&root, &safe)
    }

    /// Rewrites `name` with `edit(current text)` and records the result as
    /// a manual version labelled `label`. The text before the edit is kept
    /// in the history first, when it is not the current version already.
    ///
    /// # Errors
    /// Project, path and I/O errors; [`StoreError::NotHtml`] (from the
    /// history, before anything is read into `edit`); whatever `edit`
    /// returns. When the new version cannot be recorded, the file is put
    /// back first: an error means the page is as it was.
    pub fn edit_html<E: From<StoreError>>(
        &self,
        project_id: &str,
        name: &str,
        label: &str,
        edit: impl FnOnce(&str) -> Result<String, E>,
    ) -> Result<(ProjectFile, FileVersion), E> {
        self.edit_html_followed(project_id, name, label, None, edit)
            .map(|(file, version, _)| (file, version))
    }

    /// [`Self::edit_html`], also returning the version that holds the text
    /// from before the edit (manual edit's undo restores it). An edit the
    /// daemon sees (a slide move, a source edit) may reorder the slides:
    /// the comments on them follow, each from its own page, under the same
    /// lock ([`Self::follow_comments`]; a move knows its places,
    /// `follow.known`).
    ///
    /// # Errors
    /// As [`Self::edit_html`].
    pub fn edit_html_tracked<E: From<StoreError>>(
        &self,
        project_id: &str,
        name: &str,
        label: &str,
        follow: &SlideFollow<'_>,
        edit: impl FnOnce(&str) -> Result<String, E>,
    ) -> Result<(ProjectFile, FileVersion, FileVersion), E> {
        self.edit_html_followed(project_id, name, label, Some(follow), edit)
    }

    fn edit_html_followed<E: From<StoreError>>(
        &self,
        project_id: &str,
        name: &str,
        label: &str,
        follow: Option<&SlideFollow<'_>>,
        edit: impl FnOnce(&str) -> Result<String, E>,
    ) -> Result<(ProjectFile, FileVersion, FileVersion), E> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // The page on disk and its history: `b.html` when sent as `B.html`.
        let safe = as_on_disk(&root.dir, &validate_project_path(name)?);
        let (_, bytes) = files::read_file(&root, &safe)?;
        let before = utf8(&bytes)?;
        // Before the page on disk is kept: the page of the comments made
        // before `page_digest`.
        let around = follow.map(|_| Around::of(&root, &safe, Some(before.to_owned())));
        let previous = versions::ensure_current_version(&root.dir, &safe, before, manual())?;
        let after = edit(before)?;
        let file = files::write_file_exact(&root, &safe, after.as_bytes())?;
        let version = record_or_put_back(&root, &file.name, Some(&bytes), || {
            versions::create_version(
                &root.dir,
                &file.name,
                &after,
                NewVersion {
                    source: Some(VersionSource::Manual),
                    prompt_source: Some(PromptSource::Manual),
                    label: Some(label.to_owned()),
                    ..NewVersion::default()
                },
            )
        })?;
        if let (Some(around), Some(follow)) = (around, follow) {
            self.follow_comments(&root, project_id, &file.name, &around, &after, follow);
        }
        Ok((file, version, previous))
    }
}
