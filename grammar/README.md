# Grammar packs

The Grammar patterns Kandong looks for, one file for some HSK levels. `hsk1-2.txt` comes with the app. The others are downloaded from here when the user turns them on, so a change reaches everyone without a release.

They follow the levels of the 2021 standard (GF 0025-2021). Its points that are a word, a kind of word or a kind of sentence, such as pronouns and measure words, aren't here: the Word breakdown has the words, and the others aren't patterns that a rule can find. The explanations are Kandong's own, under its MIT license.

## Changing one

1. Edit the file, and raise its `# version:` by one. Kandong downloads only a higher one.
2. Keep `# end` last: a file without it is taken for a download cut short.
3. Run `cargo test -p kandong-core --test grammar`. Every pattern has to be found in its own example.
4. See what it finds in real sentences, or in your own with `KANDONG_TEXT=file`:
   `cargo test -p kandong-core --test grammar -- --ignored --nocapture`

## Format

Blocks with an empty line between:

```text
name | what it means
= form              (one line for each way it is written)
why it is used, where {2} is what the form's second part matched
an example | in English
```

A form is made of these, with a space between:

| | |
|---|---|
| `虽然\|尽管` | any of these words |
| `还:hái` | a word, only when read this way |
| `V` `W` | a verb; any word |
| `[V]` `[W]` | the same, and marked as part of the pattern |
| `[=]` | the last `[V]` or `[W]` again |
| `…` `……` | anything within the clause; within the sentence |
| `^` `$` | a clause starts here; ends here |
| `x?` | may be missing |
| `!x` `<!x` | must not come next; must not come before |

`{1}` is the first part that takes up words, so not `^`, `$`, `!x` or `<!x`. If two patterns claim the same words, the one with more words wins, then the first.
