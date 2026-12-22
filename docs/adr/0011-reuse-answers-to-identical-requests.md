# Answers are reused only for identical requests

Looking the same text up again, flipping back, or pressing Explain again used to ask the Backend every time. Good replies are now kept in `history.sqlite`, and `ReusingBackend`, wrapped around any Backend, gives them back when the request is the same.

"The same" means everything the model is told (instructions, text, Context, matching Terms, readings asked for) and who is told (endpoint, model, Thinking). The key is a hash of the request itself, not a list of settings, so anything that later becomes part of a prompt counts without anyone remembering to add it.

A Backend with no model set answers with whichever model its server lists first, which changes without any setting changing. So the server is asked which that is before an answer is reused, one small request. If it can't say, nothing is reused or kept. Apple Intelligence's model has no version of its own; the macOS build stands in for it.

A reply is kept only when `LookupEngine` has read it and accepted it. Otherwise a refusal, a copied text or half an answer would come back every time.

## Consequences

- Editing Context makes every earlier answer miss, as Context goes with every request.
- A long text with one paragraph added is translated anew.
- A new release that words a prompt differently starts afresh.
- Only Regenerate gets a second opinion from the same model.
- Answers carry the text that was looked up, so deleting a History entry can delete them. They expire with History, counted from when they were last used.

## Considered Options

- Key on text and model only: a new Term or Context would seem to be ignored.
- Reuse each Passage by itself: it would catch edited texts, but a Passage is translated with the text around it, and the matching is much more complex.
- Keep whole Results instead of replies: one step fewer, but corrections would skip the dictionary and My level as they are now, and each kind of Lookup would need its own format.
- Memory only: simpler, and most repeats come within minutes, but it is lost at every restart and update.
