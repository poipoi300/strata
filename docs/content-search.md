# Content search

**Ctrl+K** searches file and folder names. With the optional
[media-index](https://github.com/poipoi300/media-index) daemon running, **Tab** in
the same field switches to searching what is *inside* the files it indexed: text and
documents, PDF pages, and audio and video transcripts. **Tab** again switches back.
The palette keeps the typed text across the switch and opens in the scope it was
last in.

## Results

Each result shows the file's name, where in the file the match is (`p. 4` for a PDF
page, `1:25` for a recording), and the passage that matched, with the matched words
highlighted. Assistive technology hears the file's full path and the place.

Exact-word matches show while typing. When typing pauses for a quarter of a second,
a hybrid search that adds semantic matches replaces them. Both run off the
interface thread, and a result for any other query is dropped.

**Enter** shows the file in the preview at its page, or starts its audio or video at
its time, and reveals the file in the browser. With **Open search results directly**
on, the file opens in its default application at that place instead, when that
application has an option for it:

| Kind | Applications | Option |
| --- | --- | --- |
| Page | Evince, Papers, Atril | `--page-index=N` |
| Page | Okular | `-p N` |
| Page | Zathura | `--page=N` |
| Page | Sioyek | `--page N` |
| Page | llpp | `-page N` |
| Time | mpv, VLC, Celluloid, MPlayer | their start-time options |

Other applications open the file as usual. **Alt+Enter** and the result menu open
the containing folder, as they do for name results.

## The daemon

Strata never starts, stops, or configures `media-index`. Each request is a short
connection to `$XDG_RUNTIME_DIR/media-index.sock` (or
`~/.cache/media-index/media-index.sock` without a runtime directory) carrying one
line of JSON each way, using protocol v1's `status` and `search` commands. When
nothing answers there, Contents mode says the daemon is not running and nothing
else changes.

**Settings → General → Search & filtering → Search file contents** turns the
**Tab** switch on or off (on by default) and notes whether the daemon is running and
how many files it indexed. The file chooser searches names only.
