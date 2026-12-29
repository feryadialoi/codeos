# Pictures

Images, SVG and Mermaid diagrams drawn as real pictures in the editor, through the kitty
graphics protocol, as AgentOS does in its chat. Asked by 兴来大人 on 2026-12-29, who also
decided that Mermaid is drawn by `merman` and that the code is copied from AgentOS
(`feat/tui-pixels`) until both can use one crate.

A picture is uploaded once and shown by placeholder characters in ordinary text cells, so
scrolling, splits and pop-ups need nothing special. The code is `src/graphics.rs` (the
protocol), `src/pictures.rs` (drawing, on its own thread) and `src/preview/`.

## Requirements

- R-001: A PNG, JPEG, GIF (first frame) or WebP file opens in a tab that shows the image,
  fitted to the split and never enlarged, with its size, type and file size under it. Opening
  it again shows the same tab, and the session brings it back.
  - AC-001: Given a PNG of 40 x 20 pixels, when it is opened twice, then there is one tab,
    whose text has `40 x 20  PNG` and which has no path to save over the image.
  - AC-002: Given an image larger than the split, when it is drawn, then it fits the split
    with its shape kept; a smaller one keeps its size.
- R-002: Open Preview to the Side on an SVG shows its picture, drawn again as the text changes.
  - AC-003: Given an SVG file in a tab, when Open Preview to the Side runs, then a preview tab
    asks for its picture from the text in the tab.
- R-003: The Markdown Preview draws `mermaid` and `svg` fences and images of local files that
  stand on a line of their own. An image on the web stays its text and is never fetched.
  - AC-004: Given a Markdown text with a Mermaid fence, a local image and a web image, when
    the preview is rendered, then two pictures are asked for and the web image is its text.
- R-004: Until a picture is ready the preview shows the text it showed before pictures (box
  characters for Mermaid), or the picture that was there before the edit or the resize. When
  a drawing fails, that picture stays with the reason under it, so the preview does not jump
  while a line is half typed; without one, the text stays.
  - AC-005: Given a Mermaid fence, when its picture is not ready, then the text diagram is
    shown; when it is ready, then picture rows are; when a change to the text cannot be drawn,
    then the old picture stays with the reason under it; when a fence never had a picture,
    then its text is shown and not another fence's picture.
- R-005: A terminal without kitty graphics, `pictures = false`, and `codeos preview` show what
  they showed before. An image file then says its size and why there is no picture.
  - AC-006: Given pictures off, when a Markdown text with a Mermaid fence is rendered, then it
    is the same as `codeos preview` draws; an image tab says there is no picture.
- R-006: A drawing scrolled sideways is cut at whole cells, and copying from a preview never
  gives placeholder characters.
  - AC-007: Given a picture row cut from column 3, 4 columns wide, then it is the picture's
    cells 3 to 6 and nothing else.
  - AC-008: Given a preview with a picture, then its text has no placeholder characters.
- R-007: Drawing never blocks typing, and a drawing that crashes costs only that picture. An
  SVG cannot read other files or the network. An image over 50 megapixels, a diagram over
  50,000 characters and a broken file are not drawn.
  - AC-009: Given an SVG that links an image file, when it is drawn, then the file's pixels
    are not in it.
  - AC-010: Given an image header saying 20000 x 20000 pixels, or a file that is no image,
    when it is drawn, then the answer is an error and not a crash.
- R-008: Pictures nobody shows are freed in the terminal: when the tab closes, when a newer
  one replaces them and when CodeOS exits.
  - AC-011: Given a picture no tab shows, when the next frame is drawn, then the terminal is
    told to delete it.
- R-009: The terminal is asked about pictures in the same question as its background color, so
  starting takes no extra wait.
  - AC-012: Given the answers of a terminal with and without kitty graphics, when they are
    read, then pictures are on only for the first, with its cell size.
- R-010: `README.md`, the Markdown tutorial page, `config.toml`'s comments and `DESIGN.md`
  describe it.
  - AC-013: Given those files, when they are read, then each names pictures.
