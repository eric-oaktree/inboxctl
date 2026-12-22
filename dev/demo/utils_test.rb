#!/usr/bin/env ruby
# frozen_string_literal: true

# The harness's own tests. `task demo:utils` runs them; so does
# `ruby dev/demo/utils_test.rb`.
#
# What is worth testing here is the arithmetic a take reports itself by:
# a scene that plays slower than it was written is the one thing a
# recording cannot show, so the numbers behind it have to be right.

require "minitest/autorun"

require_relative "utils"

module Demo
  class TallyTest < Minitest::Test
    def tally = @tally ||= Tally.new

    def test_a_duration_a_command_carries_is_time_the_take_asked_for
      tally.took(0.5, ["wait", "350ms"])
      tally.took(0.2, ["wait", "1s"])
      assert_in_delta 1.35, tally.asked, 0.0001
      assert_in_delta 0.7, tally.wall, 0.0001
      assert_equal 0, tally.presses
    end

    def test_the_keys_of_a_line_are_presses_and_the_rests_between_them_are_not
      tally.took(1.0, ["send-keys-quiet", "j", "50ms", "k", "50ms", "l"])
      assert_equal 3, tally.presses
      assert_in_delta 0.1, tally.asked, 0.0001
    end

    def test_typed_text_counts_a_press_a_character
      tally.took(1.0, ["type-natural", "hello"])
      assert_equal 5, tally.presses
    end

    def test_what_a_press_cost_beyond_its_rest_is_the_wall_time_the_script_did_not_ask_for
      tally.took(2.0, ["send-keys", "a", "100ms", "b", "100ms", "c", "100ms", "d"])
      # 2s spent, 0.3s of it written into the line, over four presses.
      assert_in_delta 0.425, tally.over_the_script, 0.0001
    end

    def test_a_scene_with_no_presses_has_nothing_to_answer_for
      tally.took(0.4, ["screenshot", "demo.png"])
      assert_equal 0, tally.presses
      assert_in_delta 0.0, tally.over_the_script, 0.0001
    end

    def test_reset_starts_the_next_scene_from_nothing
      tally.took(1.0, ["send-keys", "a"])
      tally.reset
      assert_in_delta 0.0, tally.wall, 0.0001
      assert_equal 0, tally.presses
    end
  end

  # The other arithmetic a take reports: when each press happened. A score
  # written against these numbers is only as good as they are, and the clock
  # they answer to is given to them here so the test does not wait.
  class TimelineTest < Minitest::Test
    # Frame zero, and a moment `seconds` after it.
    T0 = 1000.0
    def at(seconds) = T0 + seconds

    def timeline
      @timeline ||= Timeline.new.start(T0)
    end

    def kinds = timeline.events.map(&:kind)
    def event(kind) = timeline.events.find { _1.kind == kind }
    def keys = timeline.events.select { _1.kind == "key" }

    def test_a_take_starts_at_zero
      assert_equal [0], timeline.events.map(&:ms)
    end

    def test_a_command_is_dated_by_the_moment_it_was_sent
      timeline.command(["send-keys", "g"], at(1.5))
      assert_equal 1500, keys.first.ms
    end

    def test_the_rests_on_a_key_line_space_the_presses_it_carries
      timeline.command(["send-keys-overlay", "a", "120ms", "b", "1s", "c"], at(2.0))
      assert_equal %w[a b c], keys.map(&:detail)
      assert_equal [2000, 2120, 3120], keys.map(&:ms)
    end

    def test_a_rest_at_the_end_of_a_line_moves_no_press
      timeline.command(["send-keys", "a", "500ms"], at(1.0))
      assert_equal [1000], keys.map(&:ms)
    end

    def test_typed_text_is_one_event_carrying_what_was_typed
      timeline.command(["type-natural", "INBOX"], at(0.5))
      typed = event("type")
      assert_equal "INBOX", typed.detail
      assert_equal 500, typed.ms
    end

    def test_a_command_that_presses_nothing_leaves_nothing_behind
      timeline.command(["wait", "900ms"], at(1.0))
      timeline.command(["screenshot", "demo.png"], at(2.0))
      assert_equal ["start"], kinds
    end

    def test_a_mark_says_what_the_commands_cannot
      timeline.mark("theme", "gruvbox", at: at(4.0))
      assert_equal 4000, event("theme").ms
      assert_equal "gruvbox", event("theme").detail
    end

    def test_a_mark_timed_by_the_last_key_takes_that_press
      timeline.command(["send-keys", "cmd-s"], at(3.0))
      timeline.command(["status"], at(3.4))
      timeline.mark("theme", "nord", timed_by: :last_key, at: at(3.6))
      assert_equal 3000, event("theme").ms
    end

    def test_a_mark_timed_by_a_press_that_never_happened_is_dated_now
      timeline.mark("scene", "Show every theme", timed_by: :last_key, at: at(0.8))
      assert_equal 800, event("scene").ms
    end

    def test_nothing_is_recorded_before_the_encoder_runs
      quiet = Timeline.new
      quiet.command(["send-keys", "g"], at(1.0))
      quiet.mark("theme", "nord", at: at(1.0))
      refute_predicate quiet, :started?
      assert_empty quiet.events
    end

    def test_a_second_take_counts_from_its_own_first_frame
      timeline.command(["send-keys", "g"], at(1.0))
      timeline.start(at(10.0))
      timeline.command(["send-keys", "h"], at(11.0))
      assert_equal [0, 1000], timeline.events.map(&:ms)
    end

    def test_the_file_gives_the_events_in_time_order
      timeline.command(["send-keys", "cmd-s"], at(2.0))
      timeline.command(["send-keys", "escape"], at(5.0))
      timeline.mark("theme", "nord", timed_by: :last_key, at: at(5.5))
      written = timeline.to_s.lines.grep_v(/\A#/).reject { _1.strip.empty? }
      assert_equal written, written.sort_by { Integer(_1.split.first) }
      assert_equal %w[start cmd-s escape nord], written.map { _1.split[2] || "start" }
    end

    def test_the_header_a_take_gives_is_written_as_comments
      lines = timeline.to_s(header: ["demo-themes", "recorded at 30 fps"]).lines
      assert_equal "# demo-themes\n", lines.first
      assert lines[1].start_with?("#")
    end
  end

  # The control socket lives in the snapshot, and macOS refuses to bind a
  # path near 104 bytes. The account name in the staging root is inside
  # that budget, and a name a take chooses has to stay inside it too.
  class SnapshotTest < Minitest::Test
    def test_the_control_socket_fits_the_address_the_platform_allows
      name = "feature-suite-#{Process.pid}"
      snapshot = Demo::Snapshot.new(File.join(Demo::Snapshot::ROOT, name))
      assert_operator File.realpath(File.dirname(Demo::Snapshot::ROOT)).length, :<, 20,
                      "the staging root is under a short directory"
      assert_operator snapshot.sock.length, :<, 104
    end
  end

  # A take is played over the control socket, so the window it opens has no
  # use for the keyboard and no business taking the desktop from whoever
  # started the run.
  class LaunchArgumentsTest < Minitest::Test
    def session(env = {})
      kept = ENV.to_h
      env.each { |name, value| value.nil? ? ENV.delete(name) : ENV[name] = value }
      Session.new(Settings.new(name: "launch-args-test"))
    ensure
      ENV.replace(kept)
    end

    def test_a_take_opens_its_window_without_taking_the_focus
      assert_includes session("ACTIVATE" => nil).launch_args, "--no-activate"
    end

    def test_activate_asks_for_a_window_in_front
      refute_includes session("ACTIVATE" => "1").launch_args, "--no-activate"
    end

    def test_the_socket_and_the_snapshot_are_passed_either_way
      %w[--sock --config-home --db].each do |flag|
        assert_includes session("ACTIVATE" => nil).launch_args, flag
        assert_includes session("ACTIVATE" => "1").launch_args, flag
      end
    end
  end
end
