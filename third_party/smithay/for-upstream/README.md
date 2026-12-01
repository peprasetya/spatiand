# To offer to smithay

Of what `PATCHES.md` carries, smithay's master (looked at 2026-12-01, commit 840be4e6) already has
the removal of a finished outgoing transfer (0001's first part) and the atom by `intern_atom`
(0002). One thing it lacks, and that is what there is to offer. The owner sends it; a session only
prepared it.

**Where:** a pull request to <https://github.com/Smithay/smithay>, on `master`.

**The change:** `0001-xwm-flush-new-selection.patch` here (`git apply` in a checkout of smithay) --
one line in `X11Wm::new_selection`, `src/xwayland/xwm/mod.rs`.

**Title:** xwm: flush after claiming or releasing a selection in `new_selection`

**Text:**

> `X11Wm::new_selection` queues `SetSelectionOwner` and returns without flushing the connection.
> It is called by the compositor when a Wayland client (or the compositor itself) takes the
> selection, which is outside the X11 event source's dispatch, so nothing flushes the request
> until the window manager next handles an X11 event of any kind. Until then the X server has no
> owner for the selection, and an X11 client that pastes straight away gets its
> `ConvertSelection` refused by the server (a `SelectionNotify` with property `None`), without
> the window manager ever seeing a `SelectionRequest`.
>
> To see it: start a compositor with Xwayland and no other X11 activity, set a Wayland selection,
> and at once have an X11 client call `XConvertSelection(CLIPBOARD, UTF8_STRING)`. The first
> request is refused; a second, after any X11 event has passed, is answered. With the flush the
> first is answered. `send_selection` already flushes after its `ConvertSelection` for the same
> reason.
>
> Found with an X11 client that asks for UTF8_STRING, COMPOUND_TEXT and STRING in turn and gives
> up when all three are refused (the Second Life viewers do this).

The test window that shows it is `tools/xpaste-probe.c` in this repository.
