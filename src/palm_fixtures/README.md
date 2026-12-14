# Palm-guard replay fixtures

Each `*.motion` file is a recorded (or hand-written to match a recording) sequence of Android
`MotionEvent`s plus what the palm guard must hand on to the app. `src/palm_replay_tests.rs` replays every
file through `PalmGuard::motion`, the same function the Android event loop calls, and compares the output
line by line. A new file is picked up by listing it in `FIXTURES` in that test file.

```
# comment
config grace=500 armed=0 palm_px=220        grace in ms (0 = off), pen tool armed, palm size in px (110 dp * density)
<t_ms> <ACTION> [idx=N] [canceled] <id>:<tool>:<x>,<y>:<touch_major> ...
    => FINGER START 0                       a finger touch the app receives (START MOVE END CANCEL, pointer id)
    => PEN MOVE 1                           a stylus touch (pointer index in the event) that bypasses the guard
<t_ms> tick                                 the event loop polled again (releases held finger-downs)
<t_ms> reset                                the window lost focus
```

* `ACTION`: DOWN POINTER_DOWN UP POINTER_UP MOVE CANCEL HOVER_ENTER HOVER_MOVE HOVER_EXIT OTHER.
  `idx` is `getActionIndex()` (which pointer went down/up); default 0.
* `tool`: finger stylus eraser palm mouse unknown (`getToolType`).
* `canceled` sets `FLAG_CANCELED` on the event.
* An event with no `=>` lines must produce no output at all (the guard swallowed it).
* Pointer ids are per input device on Android, so a pen and a finger may both be id 0.
