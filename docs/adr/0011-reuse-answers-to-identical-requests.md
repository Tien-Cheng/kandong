# Answers are reused only for identical requests

Looking the same text up again, flipping back, or pressing Explain again used to ask the Backend every time. Good replies are now kept in `history.sqlite`, and `ReusingBackend`, wrapped around AI backends, gives them back when the request is the same. Apple Translate runs a fresh request on each lookup because Kandong has no reliable identity for its translation model. Reopening a History entry displays its saved translation.

"The same" means everything the model is told (instructions, text, Context, matching Terms, readings asked for) and who is told (endpoint, model, Thinking). The key is a hash of the request itself, not a list of settings, so anything that later becomes part of a prompt counts without anyone remembering to add it.

A Backend with no model set answers with whichever model its server lists first, which changes without any setting changing. So the server is asked which that is before an answer is reused, one small request, and the request is then sent to that very model: looked up a second time, it could be another. (An ACP agent isn't sent the name, as not every agent takes one; if its session turns out to have another model, the answer isn't kept.) If it can't say, nothing is reused or kept. Apple Intelligence's model has no version of its own; the macOS build stands in for it.

A reply is kept only when `LookupEngine` has read it and calls it worth keeping, a stricter test than for showing it. Otherwise a refusal, a copied text or half an answer would come back every time. Regenerate replaces the old answers in one go, once all of the new Translation or Explanation is in, so one that fails, a long Explanation left partway through its parts, or one whose parts came from different models, changes nothing.

## Consequences

- Editing Context makes every earlier answer miss, as Context goes with every request.
- A long text with one paragraph added is translated anew.
- A new release that words a prompt differently starts afresh.
- Only Regenerate gets a second opinion from the same model.
- Answers belong to the text that was looked up, and are kept only while the Lookup they were given to is in History, so deleting an entry deletes them all. A Passage found in two texts is explained once for each. They expire after the History setting, counted from when they were last used.
- A server that turns down a Thinking level and answers without it has that answer kept under the level that was set. Not keeping it would mean such a server's answers were never reused.

## Considered Options

- Key on text and model only: a new Term or Context would seem to be ignored.
- Reuse each Passage by itself: it would catch edited texts, but a Passage is translated with the text around it, and the matching is much more complex.
- Keep whole Results instead of replies: one step fewer, but corrections would skip the dictionary and My level as they are now, and each kind of Lookup would need its own format.
- Memory only: simpler, and most repeats come within minutes, but it is lost at every restart and update.
