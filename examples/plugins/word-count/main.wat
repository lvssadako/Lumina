;; Word Count: counts the words of each message that is shown and shows the
;; total in the plugin's panel. Needs `messages.read` and `ui.panels`.
;;
;; Memory map (one 64 KiB page):
;;   1024..17408   the text of a message, written by Lumina through `alloc`
;;   32768..       the panel text: the number, then the suffix
;;   40000..       the suffix, " words in the messages seen" (27 bytes)
(module
  (import "lumina" "panel_set" (func $panel_set (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 40000) " words in the messages seen")
  (global $words (mut i32) (i32.const 0))

  ;; Where Lumina may write the text of a message: always the same place, since
  ;; the text is only needed until `on_message` returns.
  (func (export "alloc") (param $len i32) (result i32)
    (i32.const 1024))

  ;; Writes `n` in decimal at `at`; gives the number of digits.
  (func $write_number (param $n i32) (param $at i32) (result i32)
    (local $digits i32) (local $rest i32) (local $pos i32)
    (local.set $digits (i32.const 1))
    (local.set $rest (local.get $n))
    (block $counted
      (loop $count
        (br_if $counted (i32.lt_u (local.get $rest) (i32.const 10)))
        (local.set $rest (i32.div_u (local.get $rest) (i32.const 10)))
        (local.set $digits (i32.add (local.get $digits) (i32.const 1)))
        (br $count)))
    (local.set $pos (i32.add (local.get $at) (local.get $digits)))
    (loop $write
      (local.set $pos (i32.sub (local.get $pos) (i32.const 1)))
      (i32.store8 (local.get $pos)
        (i32.add (i32.const 48) (i32.rem_u (local.get $n) (i32.const 10))))
      (local.set $n (i32.div_u (local.get $n) (i32.const 10)))
      (br_if $write (local.get $n)))
    (local.get $digits))

  (func (export "on_message") (param $ptr i32) (param $len i32)
    (local $i i32) (local $inside i32) (local $byte i32) (local $digits i32)
    ;; A word is a run of bytes above the space.
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $byte (i32.load8_u (i32.add (local.get $ptr) (local.get $i))))
        (if (i32.le_u (local.get $byte) (i32.const 32))
          (then (local.set $inside (i32.const 0)))
          (else
            (if (i32.eqz (local.get $inside))
              (then
                (local.set $inside (i32.const 1))
                (global.set $words (i32.add (global.get $words) (i32.const 1)))))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next)))
    (local.set $digits (call $write_number (global.get $words) (i32.const 32768)))
    (memory.copy
      (i32.add (i32.const 32768) (local.get $digits))
      (i32.const 40000)
      (i32.const 27))
    (drop (call $panel_set (i32.const 32768) (i32.add (local.get $digits) (i32.const 27))))))
