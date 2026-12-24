# Fixtures

Put your own Korg files here for development, under `fixtures/local/`. That folder is git-ignored, and
so are `*.KST` folders and `*.STG`, `*.STY` and `*.SET` files, so Korg data cannot be committed by
accident.

Do not commit, and do not share, Korg factory Sounds, Samples or Styles, or purchased third-party packs.

Expected layout once the Pa5X reader exists (Milestone 3):

```
fixtures/local/
    MySet.KST/            a Pa5X set is a folder; STYLE/ holds one .STG file per Style
```

Tests that need Korg data skip themselves when `fixtures/local/` is empty, so the project builds and
tests cleanly without any Korg files.
