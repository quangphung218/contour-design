//! In-place edits of an HTML file (preview inspect and text edits, spec
//! 1.2): one read-modify-write under the version lock, recorded as a
//! manual version.

use crate::comment_pages::{Around, SlideFollow};
use crate::error::{Result, StoreError};
use crate::files::{self, Over};
use crate::paths::{as_on_disk, validate_project_path};
use crate::store::{MOVED_TRIES, Store, record_or_put_back, utf8};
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
    /// When the page changed on disk while `edit` ran (an agent's shell
    /// writes it with no lock), nothing is written: what it holds now is
    /// kept too and `edit` runs again on it, up to [`MOVED_TRIES`] times.
    ///
    /// # Errors
    /// Project, path and I/O errors; [`StoreError::NotHtml`] (from the
    /// history, before anything is read into `edit`); whatever `edit`
    /// returns; [`StoreError::Conflict`] when the page changed each time.
    /// When the new version cannot be recorded, the file is put back
    /// first: an error means the page is as it was.
    pub fn edit_html<E: From<StoreError>>(
        &self,
        project_id: &str,
        name: &str,
        label: &str,
        edit: impl FnMut(&str) -> Result<String, E>,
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
        edit: impl FnMut(&str) -> Result<String, E>,
    ) -> Result<(ProjectFile, FileVersion, FileVersion), E> {
        self.edit_html_followed(project_id, name, label, Some(follow), edit)
    }

    fn edit_html_followed<E: From<StoreError>>(
        &self,
        project_id: &str,
        name: &str,
        label: &str,
        follow: Option<&SlideFollow<'_>>,
        mut edit: impl FnMut(&str) -> Result<String, E>,
    ) -> Result<(ProjectFile, FileVersion, FileVersion), E> {
        let root = self.root_for(project_id)?;
        let _guard = self.versions_guard();
        // The page on disk and its history: `b.html` when sent as `B.html`.
        let safe = as_on_disk(&root.dir, &validate_project_path(name)?);
        let (file, mut bytes) = files::read_file(&root, &safe)?;
        let mut changed_at = file.mtime;
        let mut tries = 0;
        // An agent's shell writes the page with no lock: the page is
        // written only while it holds what the edit was made from. Else
        // what it holds now is kept and the edit made again from it (a
        // tag compare in `edit` then refuses, an element gone fails).
        let (file, version, previous, around, after) = loop {
            let before = utf8(&bytes)?;
            // Before the page on disk is kept: the page of the comments
            // made before `page_digest`.
            let around = follow.map(|_| Around::of(&root, &safe, Some(before.to_owned())));
            let kept = self.kept(project_id, changed_at);
            let previous = versions::ensure_current_version(&root.dir, &safe, before, kept)?;
            let after = edit(before)?;
            match files::write_file_exact_if(&root, &safe, after.as_bytes(), Some(&bytes))? {
                Over::Written(file) => {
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
                    break (file, version, previous, around, after);
                }
                Over::Moved(None) => return Err(StoreError::FileNotFound.into()),
                Over::Moved(Some(now)) => {
                    tries += 1;
                    if tries >= MOVED_TRIES {
                        return Err(StoreError::Conflict(
                            "the page keeps changing while it is edited; try again".into(),
                        )
                        .into());
                    }
                    // Changed during this edit: from outside, just now.
                    bytes = now;
                    changed_at = crate::store::now_f64();
                }
            }
        };
        if let (Some(around), Some(follow)) = (around, follow) {
            self.follow_comments(&root, project_id, &file.name, &around, &after, follow);
        }
        Ok((file, version, previous))
    }
}
