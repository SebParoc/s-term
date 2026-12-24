# alacritty_terminal, with whole emoji

[alacritty_terminal](https://github.com/alacritty/alacritty) 0.24.2 (Apache 2.0, see `LICENSE-APACHE`), S-term's
terminal emulation, plus a small one for its prompts and this one: an emoji made of several characters takes the cells of its first one.

Why: `Term::input` gives each character the cells of its own width. 👩‍💻 is a woman, a zero-width joiner and a laptop, so it
took four cells, and the joiner between them did nothing; 👍🏽 took four as well, two of them a brown square. Ghostty, Kitty
and WezTerm give both two cells, and the programs that draw by columns (Claude Code among them) count two, so their lines came out
too wide. It has to be here: how far a character moves the cursor is decided nowhere else.

What differs from 0.24.2:

- `src/term/mod.rs`: `Term::continues_emoji` is new, and `input` puts a character it says yes to with the zero-width ones
  of the cell before the cursor. Those are the emoji after a joiner, and a skin tone after an emoji. Selecting, searching and
  copying read a cell with its zero-width characters already, so they give the whole sequence.
- `set_hyperlink` ends the row above where S-term's prompt begins (`s-term-prompt:`), so that a wider window doesn't join output
  without an end of line and the prompt after it (tested in `src/commands.rs`).
- `src/grid/resize.rs`: rows that a narrower window adds on the screen use up the blank rows below the cursor before anything goes
  into the scrollback, and a wider one gives them back while a blank row is left there, so the screen's top stays where it is
  (tested in `src/commands.rs`).
- `src/grid/mod.rs`: `Grid::scrolled` is new: how many lines went up past the screen's top, so that `src/phone.rs` can give each line
  a number that stays (a full history has no other sign of having moved).
- The crate's `tests` folder (46 MB of recordings) and the test that reads it aren't here.

Flags are left as they are: their two letters are a cell wide each, and S-term draws one picture over both (`src/render.rs`).

S-term's `src/emoji.rs` tests what is in the cells after such a sequence. To update: take the new version's `src`, put
`continues_emoji` with its use, the lines in `set_hyperlink`, the change in `src/grid/resize.rs` and `Grid::scrolled` back, and run
those tests.
