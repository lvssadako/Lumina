;; Remember Count: counts the messages that are shown, shows the total in the
;; plugin's panel and keeps it in its private storage, so that it is still there
;; the next time Lumina starts. Needs `messages.read`, `ui.panels` and `storage`.
;;
;; Memory map (one 64 KiB page):
;;   1024..17408   the text of a message, written by Lumina through `alloc`
;;   3000          the storage key, "total" (5 bytes)
;;   3100..3116    what `storage_get` wrote: the saved total, in decimal
;;   32768..       the panel text: the number, then the suffix
;;   40000..       the suffix, " messages seen, kept between runs" (33 bytes)
(module
  (import "lumina" "panel_set" (func $panel_set (param i32 i32) (result i32)))
  (import "lumina" "storage_get"
    (func $storage_get (param i32 i32 i32 i32) (result i32)))
  (import "lumina" "storage_set"
    (func $storage_set (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 3000) "total")
  (data (i32.const 40000) " messages seen, kept between runs")
  (global $total (mut i32) (i32.const 0))

  (func (export "alloc") (param $len i32) (result i32)
    (i32.const 1024))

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

  ;; Shows the total in the panel.
  (func $show
    (local $digits i32)
    (local.set $digits (call $write_number (global.get $total) (i32.const 32768)))
    (memory.copy
      (i32.add (i32.const 32768) (local.get $digits))
      (i32.const 40000)
      (i32.const 33))
    (drop (call $panel_set (i32.const 32768) (i32.add (local.get $digits) (i32.const 33)))))

  ;; Reads the saved total, if there is one, and shows it.
  (func (export "init")
    (local $length i32) (local $i i32) (local $byte i32)
    (local.set $length
      (call $storage_get (i32.const 3000) (i32.const 5) (i32.const 3100) (i32.const 16)))
    ;; A negative answer is a code: nothing is saved yet.
    (if (i32.gt_s (local.get $length) (i32.const 0))
      (then
        (block $done
          (loop $next
            (br_if $done (i32.ge_u (local.get $i) (local.get $length)))
            (local.set $byte (i32.load8_u (i32.add (i32.const 3100) (local.get $i))))
            ;; Anything that is not a digit ends the number.
            (br_if $done (i32.gt_u (i32.sub (local.get $byte) (i32.const 48)) (i32.const 9)))
            (global.set $total
              (i32.add
                (i32.mul (global.get $total) (i32.const 10))
                (i32.sub (local.get $byte) (i32.const 48))))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $next)))
        (call $show))))

  (func (export "on_message") (param $ptr i32) (param $len i32)
    (local $digits i32)
    (global.set $total (i32.add (global.get $total) (i32.const 1)))
    ;; The number is written where the panel text starts, and also kept.
    (local.set $digits (call $write_number (global.get $total) (i32.const 32768)))
    (drop (call $storage_set (i32.const 3000) (i32.const 5) (i32.const 32768) (local.get $digits)))
    (call $show)))
