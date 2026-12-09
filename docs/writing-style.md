# Writing style for docs

This page gives the rules for the README files and the guides in `docs/`.
It is for anyone who writes or reviews Contour docs.

The rules come from two sources:

- [ASD-STE100 Simplified Technical English](https://www.asd-ste100.org/) (Issue 9) controls the sentence.
- The [Google developer documentation style guide](https://developers.google.com/style) controls the page.

If the two sources disagree, STE wins for steps and warnings. Google wins for page structure, links, code, and headings.

## Words

- Use one term for one concept on all pages. For example, do not write "project" and "workspace" for the same thing.
- Use the simple word: `use`, not `utilize`; `start`, not `initiate`; `make sure`, not `ensure that`.
- Use verbs, not nouns made from verbs: "Install the app", not "Perform the installation of the app".
- Write UI labels in **bold** and commands, paths, flags, and values in `code font`, exactly as they appear.
- Keep noun clusters to 3 words or fewer.
- Keep `a`, `the`, and `that`. Do not remove them to save space.
- Use British spelling (`behaviour`, `colour`, `licence`), as in the rest of the repo. Code names keep their own spelling.

## Sentences

- Write an instruction in 20 words or fewer. Write a description in 25 words or fewer.
- Write one instruction in one sentence. Use the imperative: "Run `make check`."
- Put the condition first: "If the build fails, run `make clean`."
- Use the active voice and the simple present tense.
- Write one topic in one paragraph, with 6 sentences or fewer.

## Steps, warnings, and notes

- Write a procedure as a numbered list. Each step has one action.
- If the reader must check a result, write it after the action: "Run `make check`. Each crate shows `ok`."
- In a warning, give the instruction first and the reason second: "Do not delete `target/`. The next build takes 20 minutes."
- Use **Warning** for a risk of data loss and **Caution** for a risk to the system. Use **Note** for information with no risk.
- Do not put an instruction inside a note.

## Pages

- Start each page with 1 or 2 sentences: what the page helps you do and who it is for.
- Put the prerequisites in a "Before you begin" section, before the steps.
- Write headings in sentence case. Start a task heading with a verb ("Install the app"). Use a noun phrase for a concept ("How sync works").
- Before you change the words of a heading, search for links to its anchor. `make links` finds broken anchors.
- Address the reader as "you". Do not write "we" or "let's".
- Introduce a list with a full sentence that ends with a colon. Use a table for items that have 2 or more attributes.
- Write link text that tells where the link goes. Do not write "click here".
- Do not use idioms, metaphors, or Latin abbreviations. Write "for example", not "e.g."; "that is", not "i.e."; name the items, not "etc.".
- Do not write "simply", "just", "easy", "obviously", or "please".
- Write dates as `2026-12-09` or `9 December 2026`. Put a space between a number and its unit: `16 GB`.

## Vietnamese docs

STE has no Vietnamese standard. Use the same limits for `README.vi.md` and the other Vietnamese pages:

- Count words by syllable and do not count code. Keep instructions to 20 words and descriptions to 25.
- Start an instruction with a verb: "Chạy `make check`." Do not write "Bạn nên chạy…".
- Do not use filler words: "việc", "sự", "tiến hành", "thực hiện", "một cách".
- Keep English technical terms (`commit`, `branch`, `deploy`). Use the same term on all pages.

## Check sentence length

Run the checker on each Markdown file that you changed:

```sh
scripts/check-doc-sentences.py docs/getting-started.md
```

The script prints each sentence over 25 words and exits with code 1 if it finds one.
It skips code, tables, headings, and HTML lines. To list sentences over 20 words, add `--max 20`.
Then read the result and shorten each instruction in the list.
