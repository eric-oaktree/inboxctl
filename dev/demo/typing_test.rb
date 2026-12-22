#!/usr/bin/env ruby
# frozen_string_literal: true

# The typist's tests. `task demo:typing` runs them; so does
# `ruby dev/demo/typing_test.rb`.

require "minitest/autorun"
require "shellwords"

require_relative "typing"

module Demo
  module Typing
    # The words a generated line may carry: a duration, a named key, or a
    # single character. Taken from the library, so a new named key is
    # covered the day it is added.
    KEY_NAMES = (NAMED.values + %w[backspace]).freeze
    DURATION = /\A\d+ms\z/

    SENTENCE = "Hello, this is an example of writing e-mail. Send it?"

    module Helpers
      def typist(seed: 4321, **options)
        Typist.new(seed: seed, **options)
      end

      # Every argument of every `send-keys` line, flattened.
      def words(typist)
        typist.commands.select { _1.first.start_with?("send-keys") }.flat_map { _1[1..] }
      end

      def keys(typist)
        words(typist).reject { _1.match?(DURATION) }
      end

      # Every pause in the script, in seconds, wherever it was written.
      def pauses(typist)
        typist.commands.flat_map do |args|
          args.select { _1.match?(DURATION) }.map { _1.to_i / 1000.0 }
        end
      end
    end

    class SeedTest < Minitest::Test
      include Helpers

      def test_the_same_seed_types_the_same_take_twice
        first = typist.type(SENTENCE)
        second = typist.type(SENTENCE)
        assert_equal first.commands, second.commands
        assert_in_delta first.seconds, second.seconds, 1e-9
      end

      def test_another_seed_types_another_take
        refute_equal typist(seed: 1).type(SENTENCE).commands,
                     typist(seed: 2).type(SENTENCE).commands
      end

      def test_a_seed_may_be_named_rather_than_numbered
        assert_equal typist(seed: "inbox-tour").type(SENTENCE).commands,
                     typist(seed: "inbox-tour").type(SENTENCE).commands
        refute_equal typist(seed: "inbox-tour").type(SENTENCE).commands,
                     typist(seed: "compose-tour").type(SENTENCE).commands
      end

      def test_a_named_seed_hashes_the_same_way_in_every_process
        # `String#hash` is salted per process, which would give a different
        # movie on every run; this one may not.
        digest = Typing.seed_value("inbox-tour")
        assert_equal digest, IO.popen(
          [RbConfig.ruby, "-r", File.expand_path("typing", __dir__), "-e",
           'print Demo::Typing.seed_value("inbox-tour")'], &:read
        ).to_i
      end

      def test_reset_returns_to_the_first_keystroke
        one = typist
        before = one.type(SENTENCE).commands
        assert_equal before, one.reset.type(SENTENCE).commands
        assert_in_delta 0.0, one.reset.seconds, 1e-9
        assert_empty one.commands
      end

      def test_a_typist_carries_on_where_the_last_call_left_off
        # A seed names a whole session: the second line of a take differs
        # from the first even where the text is the same.
        one = typist
        one.type(SENTENCE)
        first = one.commands.dup
        one.type(SENTENCE)
        refute_equal first, one.commands[first.length..]
      end
    end

    class KeystrokeTest < Minitest::Test
      include Helpers

      def test_without_errors_every_character_is_pressed_once_and_in_order
        one = typist(error_rate: 0.0, hesitation_rate: 0.0).type(SENTENCE)
        typed = keys(one).map { |key| NAMED.key(key) || key }
        assert_equal SENTENCE, typed.join
      end

      def test_errors_are_taken_back_with_backspaces
        clean = keys(typist(error_rate: 0.0).type(SENTENCE))
        sloppy = keys(typist(error_rate: 0.25).type(SENTENCE))
        assert_empty clean.grep("backspace")
        refute_empty sloppy.grep("backspace")
        # Whatever the detour, the correction leaves as many characters
        # standing as a clean run types.
        assert_equal clean.length, sloppy.length - (2 * sloppy.count("backspace"))
      end

      def test_a_wrong_key_is_one_a_neighbouring_finger_would_hit
        one = typist(error_rate: 1.0, late_notice: 0.0, hesitation_rate: 0.0)
        pressed = keys(one.type("the quick brown fox"))
        pressed.each_cons(2) do |wrong, correction|
          next unless correction == "backspace"
          next unless wrong.length == 1 && wrong.match?(/[a-z]/)

          # Every character the run puts on screen and takes back again is
          # either the key beside the one meant or the one meant twice.
          assert_includes NEIGHBOURS.keys, wrong
        end
      end

      def test_every_word_of_a_line_is_a_key_or_a_duration
        one = typist(error_rate: 0.2).type("Subject: 3 files, 50% at café?\n")
        refute_empty words(one)
        words(one).each do |word|
          next if word.match?(DURATION)
          next if KEY_NAMES.include?(word)

          assert_equal 1, word.length, "#{word.inspect} is neither a key nor a duration"
        end
      end

      def test_keystrokes_are_the_events_a_line_is_built_from
        one = typist(error_rate: 0.1)
        events = one.keystrokes(SENTENCE)
        assert_equal events.map(&:first).uniq.sort, %i[key pause]
        one.reset
        one.type(SENTENCE)
        assert_equal events.count { _1.first == :key }, keys(one).length
      end
    end

    class RhythmTest < Minitest::Test
      include Helpers

      # A metronome, so the rests can be compared without the wobble.
      def steady(**options)
        typist(variation: 0.0, error_rate: 0.0, hesitation_rate: 0.0, **options)
      end

      def rest_after(character)
        pauses(steady.type("a#{character}a")).fetch(1)
      end

      def test_a_hand_rests_longer_after_a_word_and_longer_still_after_a_sentence
        letter = rest_after("a")
        space = rest_after(" ")
        clause = rest_after(",")
        sentence = rest_after(".")
        assert_operator space, :>, letter
        assert_operator clause, :>, space
        assert_operator sentence, :>, clause
      end

      def test_a_capital_costs_the_hand_a_shift
        assert_operator rest_after("A"), :>, rest_after("a")
      end

      def test_typing_faster_takes_less_time
        slow = steady(wpm: 40).type(SENTENCE)
        fast = steady(wpm: 120).type(SENTENCE)
        assert_operator fast.seconds, :<, slow.seconds
        # Three times the words a minute is a third of the time. The rests
        # around words are quoted at one speed and taken at the beat, so a
        # hand asked to go faster goes faster over a space as well as over
        # a letter, and the knob keeps meaning the same thing at 300 wpm as
        # it does at 40.
        assert_in_delta 3.0, slow.seconds / fast.seconds, 0.01
      end

      def test_a_wandering_hand_is_no_slower_on_average_than_a_steady_one
        # A long line, so the draws average out: `variation` says how far
        # the beat wanders, and nothing about how fast the take is.
        line = "the quick brown fox jumps over the lazy dog " * 20
        steady_seconds = typist(variation: 0.0, error_rate: 0.0, hesitation_rate: 0.0).type(line).seconds
        wandering = typist(variation: 0.5, error_rate: 0.0, hesitation_rate: 0.0).type(line).seconds
        assert_in_delta steady_seconds, wandering, steady_seconds * 0.05
      end

      def test_characters_are_taken_back_at_the_beat_and_not_at_a_fixed_pace
        slow = steady(wpm: 40).backspace(8)
        fast = steady(wpm: 120).backspace(8)
        assert_equal 8, keys(slow).count("backspace")
        assert_equal 8, keys(fast).count("backspace")
        assert_operator fast.seconds, :<, slow.seconds
      end

      def test_the_beat_wanders_only_where_variation_asks_it_to
        even = pauses(steady.type("aaaaaaaaaa"))
        assert_equal 1, even.uniq.length
        assert_operator pauses(typist(variation: 0.5, error_rate: 0.0).type("aaaaaaaaaa")).uniq.length,
                        :>, 1
      end

      def test_errors_and_hesitation_cost_the_take_time
        assert_operator typist(error_rate: 0.3, hesitation_rate: 0.0).type(SENTENCE).seconds,
                        :>, typist(error_rate: 0.0, hesitation_rate: 0.0).type(SENTENCE).seconds
        assert_operator typist(error_rate: 0.0, hesitation_rate: 0.9).type(SENTENCE).seconds,
                        :>, typist(error_rate: 0.0, hesitation_rate: 0.0).type(SENTENCE).seconds
      end

      def test_the_script_spends_exactly_as_long_as_the_typist_reports
        one = typist(error_rate: 0.15, hesitation_rate: 0.15).type(SENTENCE)
        written = pauses(one)
        # Each pause is written to the millisecond, and nothing else is lost.
        assert_in_delta one.seconds, written.sum, 0.001 * written.length
      end
    end

    class ScriptTest < Minitest::Test
      include Helpers

      def test_a_line_carries_no_more_presses_than_it_was_told_to
        one = typist(keys_per_command: 6).type(SENTENCE)
        lines = one.commands.select { _1.first.start_with?("send-keys") }
        assert_operator lines.length, :>, 1
        lines.each { |args| assert_operator args[1..].count { !_1.match?(DURATION) }, :<=, 6 }
      end

      def test_a_long_pause_is_written_as_a_wait_of_its_own
        one = typist(hesitation_rate: 1.0, hesitation: [2.0, 2.5], wait_threshold: 1.0)
        one.type("one two three")
        waits = one.commands.select { _1.first == "wait" }
        refute_empty waits
        waits.each { |args| assert_operator args.last.to_i, :>=, 1000 }
      end

      def test_a_short_pause_stays_on_the_key_line
        one = typist(hesitation_rate: 1.0, hesitation: [0.2, 0.3], wait_threshold: 1.0)
        one.type("one two three")
        assert_empty one.commands.select { _1.first == "wait" }
      end

      def test_the_script_gives_its_arguments_back_through_the_shell
        one = typist(error_rate: 0.2).type(%(Say "hi", it's $HOME; 100% fine.))
        parsed = one.to_script.lines.map { |line| Shellwords.split(line) }
        assert_equal one.commands, parsed
      end

      def test_waits_and_other_commands_keep_their_place_in_the_script
        one = typist(error_rate: 0.0)
        one.type("hi")
        one.wait(0.75)
        one.command("screenshot", "demo.png")
        one.type("there")
        names = one.commands.map(&:first)
        assert_equal ["wait", "screenshot"], names[1, 2]
        assert_equal ["wait", "750ms"], one.commands[1]
        assert_operator names.length, :>=, 4
      end

      def test_a_named_wait_counts_toward_the_length_of_the_take
        one = typist
        before = one.type("hi").seconds
        assert_in_delta before + 0.75, one.wait(0.75).seconds, 1e-9
      end

      def test_pressing_keys_rests_between_them
        one = typist.press("cmd-n", "escape", "tab")
        assert_equal 1, one.commands.length
        args = one.commands.first[1..]
        assert_equal %w[cmd-n escape tab], args.reject { _1.match?(DURATION) }
        assert_equal 2, args.count { _1.match?(DURATION) }
      end

      def test_the_overlay_names_the_drawing_command
        plain = typist(overlay: false).type("hi").commands.first.first
        drawn = typist(overlay: true).type("hi").commands.first.first

        assert_equal "send-keys-overlay", drawn
        # Not the bare `send-keys`, which follows whatever `overlay` last
        # said: a typist told not to draw stays undrawn under a take that
        # turned the overlay on for its other presses.
        assert_equal "send-keys-quiet", plain
      end

      def test_play_hands_each_line_to_the_cli_with_the_socket_ahead_of_it
        one = typist(error_rate: 0.0).type("hi")
        one.wait(0.2)
        ran = []
        one.play(cli: "./inboxctl-cli", sock: "/tmp/demo.sock", runner: ->(args) { ran << args })
        assert_equal one.commands.length, ran.length
        ran.each_with_index do |args, index|
          assert_equal ["./inboxctl-cli", "--sock", "/tmp/demo.sock", *one.commands[index]], args
        end
      end

      def test_play_leaves_the_socket_out_where_none_is_named
        ran = []
        typist.type("hi").play(cli: "./inboxctl-cli", runner: ->(args) { ran << args })
        refute_includes ran.first, "--sock"
      end
    end

    class StyleTest < Minitest::Test
      include Helpers

      def test_an_unknown_option_is_refused_by_name
        error = assert_raises(ArgumentError) { Typist.new(seed: 1, speed: 2) }
        assert_includes error.message, "speed"
      end

      def test_a_style_refuses_a_speed_nothing_can_type_at
        assert_raises(ArgumentError) { Style.new(wpm: 0) }
        assert_raises(ArgumentError) { Style.new(keys_per_command: 0) }
      end

      def test_a_style_is_shared_between_typists_and_changed_a_field_at_a_time
        house = Style.new(wpm: 90, error_rate: 0.0)
        assert_equal Typist.new(seed: 5, style: house).type(SENTENCE).commands,
                     Typist.new(seed: 5, wpm: 90, error_rate: 0.0).type(SENTENCE).commands
        assert_equal house.error_rate, house.with(wpm: 30).error_rate
        assert_equal 30, house.with(wpm: 30).wpm
        assert_equal 90, house.wpm
      end
    end
  end
end
