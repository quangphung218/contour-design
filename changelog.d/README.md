# Changelog lines of the next release

Each pull request with a change that users can see adds one file here:
`<slug>.<group>.md`. The groups are `highlights`, `added`, `changed`,
`removed`, `fixed`, and `security`.

For example, `export-timeout.fixed.md` contains this line:

```markdown
- Fail exports within a minute when Chrome quits, instead of waiting forever (#270).
```

`make version` moves the lines into `CHANGELOG.md` and deletes the files. This
README stays, so that Git keeps the directory. For the rules, see
[Changelog lines](../CONTRIBUTING.md#changelog-lines).
