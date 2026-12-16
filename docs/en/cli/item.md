# item command

`item` handles single-item inspection, export, PDF-related work, and most library-mutating actions.

## Read-oriented subcommands

```bash
zot --json item get ATTN001
zot --json item related ATTN001 --limit 10
zot item open ATTN001
zot item open ATTN001 --url
zot --json item pdf ATTN001
zot --json item pdf ATTN001 --pages 1-3
zot --json item fulltext ATTN001
zot --json item children ATTN001
zot --json item download ATCH005
zot --json item deleted --limit 20
zot --json item versions --since 1200
zot --json item outline ATTN001
zot item export ATTN001 --format bibtex
zot item cite ATTN001 --style nature
```

Notes:

- `item pdf` and `item fulltext` take the parent item key and extract text from its first PDF attachment
- Desktop reads check the parent object version separately from the child list's library version. Retry `desktop-read-inconsistent` after editing or syncing finishes
- `item pdf --annotations` reads annotations already embedded in the PDF
- `item children` batches notes, attachments, and annotations together
- `item download` requires an attachment key, not a parent item key
- `item deleted` lists items currently in Trash
- `item versions` returns the remote item-version map for sync or troubleshooting work
- `item outline` depends on local PDF availability and the document actually containing bookmarks

Supported citation styles:

- `apa`
- `nature`
- `vancouver`

## Creating items

Explicit aliases:

```bash
zot --json item add-doi 10.1038/nature12373 --collection COLL001 --tag reading --attach-mode auto
zot --json item add-url https://arxiv.org/abs/1706.03762 --tag transformers --attach-mode auto
zot --json item add-file paper.pdf --doi 10.1038/nature12373 --collection COLL001 --tag imported
```

Backwards-compatible `create` usage:

```bash
zot --json item create --doi 10.1038/nature12373 --tag reading --attach-mode auto
zot --json item create --url https://example.com/paper --collection COLL001
zot --json item create --pdf paper.pdf --doi 10.1038/nature12373
```

`attach-mode`:

- `auto`
- `linked-url`
- `none`

The `auto` OA PDF cascade runs in this order:

1. Unpaywall
2. arXiv relation
3. Semantic Scholar
4. PubMed Central

## Update, trash, restore, and attachments

```bash
zot --json item update ATTN001 --title "New Title" --field publicationTitle=Nature
zot --json item trash ATTN001
zot --json item restore ATTN001
zot --json item attach ATTN001 --file supplement.pdf
zot --json item download ATCH005 --output downloads/
```

`update`, `trash`, `restore`, and `attach` default to the Zotero Web API.
`update` also supports explicit `--write-backend local`; see [local content operations](./local-write.md). For Web writes, check first that:

1. `doctor` has been run
2. `ZOT_API_KEY` is configured
3. `ZOT_LIBRARY_ID` is configured

Notes:

- `item attach` uploads a new attachment
- `item download` is a read-only local file copy and needs no Web API
  credentials. It does not overwrite an existing destination unless you
  inspect it and explicitly add `--force`

## merge

```bash
zot --json item merge KEEP001 DUPE001
zot --json item merge KEEP001 DUPE001 --confirm
```

Notes:

- it is preview-first by default; without `--confirm`, nothing is written
- preview and confirm both use the Zotero Web API; configure `library_id` and `api_key` before confirmation
- `--keep` selects which item survives; without it, the first key is kept
- only top-level bibliographic items are supported
- the preview reports metadata fills, added tags / collections, child re-parent count, skipped duplicate attachments, plus `skipped_incompatible_fields` and `relations_to_add`
- items of different types can be merged; the keeper keeps its own type, and source fields invalid for that type are skipped and listed in `skipped_incompatible_fields`
- on `--confirm` the keeper gains a `dc:replaces` relation for every merged item, so citations already inserted in Word / LibreOffice keep resolving; merged items go to Trash, not permanent deletion
- Web API merge retains its multi-request, non-transactional semantics; applied results continue to include `already_applied`
- if you are merging from duplicate-detection results first, `library duplicates-merge` remains available

## note / tag / annotation / scite

Note and annotation mutations still use the Web API. Single-item `item tag add/remove` can explicitly select the Local API; see [local content operations](./local-write.md). Without `--write-backend local` they still use Web. `item tag batch` remains Web-only. Do not describe the built-in connector or legacy Local HTTP as write transports for these commands.

### notes

Look for children with `kind` equal to `note` under `data[parentKey]` in `item children`. The same fields appear in `item get` under `data.notes` and in `item note list` and `item note search` results.

- `content` holds plain text. Note search still matches visible text.
- `markdown` retains labels and destinations for excerpts.
- `links` lists each anchor in order with its `text`, complete `href`, and a `kind` hint inferred from labels, headings or hosts. The hints are `interpretation`, `code`, `dataset`, `project` and `other`.

Only absolute HTTP(S) and Zotero anchor destinations are extracted. The CLI never visits them. Notes without supported links return an empty array. Use `item children` with an open desktop library. Note list and search require a SQLite snapshot.

```bash
zot --json item children ATTN001 | jq '.data.ATTN001[] | select(.kind == "note") | .links[]'
```

```bash
zot --json item note list ATTN001
zot --json item note search transformer --limit 10
zot --json item note add ATTN001 --content "Key finding: ..."
zot --json item note update NOTE001 --content "Revised note"
zot --json item note delete NOTE001
```

### tags

```bash
zot --json item tag list ATTN001
zot --json item tag add ATTN001 --tag important --tag reading-list
zot --json item tag remove ATTN001 --tag obsolete
zot --json item tag add ITEMABCD --tag 待读 --write-backend local
zot --json item tag remove ITEMABCD --tag obsolete --write-backend local
# Preview first; this command does not write
zot --json item tag batch --tag test --add-tag verified --limit 50
# After reviewing matched/affected/sample_keys, confirm with the same arguments
zot --json item tag batch --tag test --add-tag verified --limit 50 --max-affected 50 --confirm
```

`item tag batch` returns `state: preview` by default and distinguishes all filter matches
(`matched`) from the `--limit`-selected targets (`affected`). Only `--confirm` calls the Web API;
the command fails before writing when the selected count exceeds `--max-affected` (default 50).
A confirmed run reports every add/remove operation. Treat `state: partial` or any
`failed_operations > 0` as a partial failure, not full success.

### annotations

```bash
zot --json item annotation list --item-key ATTN001 --limit 50
zot --json item annotation search "core finding" --limit 20
zot --json item annotation create ATCH005 --page 1 --text "attention mechanisms" --color "#2ea043"
zot --json item annotation create-area ATCH005 --page 1 --x 0.10 --y 0.20 --width 0.30 --height 0.10
```

Notes:

- annotation creation is PDF-first and requires a locally readable PDF attachment
- `create` locates text by phrase
- `create-area` creates an image-style annotation from normalized coordinates:
  values must be finite, `x/y` must be in `[0,1)`, sizes must be positive, and
  the rectangle must remain inside the unit page

### Scite

```bash
zot --json item scite report --item-key ATTN001
zot --json item scite report --doi 10.1038/nature12373
zot --json item scite search "attention" --limit 10
zot --json item scite retractions --collection COLL001 --limit 50
```

## Usage guidance

- find the item first with `library search` or `library citekey`
- switch to `item` when the task becomes single-item and detail-oriented
- use `collection` for actual Zotero collection maintenance
- use `workspace` for long-lived topic sets
