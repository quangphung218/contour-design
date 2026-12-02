---
name: diff-review
description: Render the patch-edit run's accumulated changes as a reviewable diff, ask the user through a `<question-form>`, and persist the user's accept / reject decision into the artifact manifest.
od:
  scenario: code-migration
  mode: review
---

# Diff review

Spec §20.3 / §21.3.2: a code-migration / tune-collab handoff is
worthless without a human-reviewable diff. This atom is the
"present the patch, capture the decision" stage.

## Inputs

- The project cwd's accumulated edits since the run started (or
  since the previous diff-review iteration).
- `plan/steps.json` for context per file.

## Output

```text
project-cwd/
└── review/
    ├── diff.patch        # unified diff (git apply-shaped)
    ├── summary.md        # human-friendly per-file walkthrough
    ├── decision.json     # { decision: 'accept' | 'reject' | 'partial', accepted_files: [...], rejected_files: [...], reviewer: 'user' | 'agent' }
    └── meta.json         # { generatedAt, atomDigest, planRevision }
```

The atom asks with a `<question-form id="diff-review">` in the
assistant message: a radio with the three top-level decisions
(`accept` / `reject` / `partial`), one radio per touched file
(`accept` / `reject`, read on `partial` only) and an optional note.
The answer comes back as the next user message
(`[form answers — diff-review]`); the agent then writes
`decision.json` itself. On `partial` every touched file must be in
`accepted_files` or `rejected_files`; ask again for the missing ones.

## Convergence

The atom completes when `decision.json` has a non-empty `decision`.
Acceptance writes `handoffKind: 'patch'` (or `'deployable-app'`
when a successful build-test is on file) into the eventual
artifact manifest; rejection rolls back the patch via `git restore`
or the equivalent in the `code-import`-bound repo path.

## Anti-patterns the prompt fragment forbids

- Skipping the form and assuming acceptance.
- Generating a `decision.json` that lacks `accepted_files` /
  `rejected_files` on `partial` decisions.
- Rolling back files outside `plan/steps.json`'s union of
  `files[]` — the patch boundary is a contract.

## Status

In Contour the agent runs this atom from the prompt: the plugin prompt's
`## Diff review` block names the form and the `decision.json` shape.
