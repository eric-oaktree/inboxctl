#!/usr/bin/env ruby
# frozen_string_literal: true

# The editor library's tests. `task demo:editing` runs them; so does
# `ruby dev/demo/editing_test.rb`.
#
# The window is stood in for by a buffer that answers `status` the way the
# real one does, including the part that makes this library necessary: Down
# moves one *wrapped* row, so a long line takes several presses and a short
# one takes a single press.

require "fileutils"
require "minitest/autorun"
require "tmpdir"

require_relative "editing"

module Demo
  module Editing
    # A window with one file open in its editor.
    class FakeWindow
      attr_reader :pressed, :overlaid, :actions, :saved, :closed, :width, :preset

      # The presses both built-in presets answer the same way.
      SHARED_KEYS = {
        "home" => :line_start,
        "ctrl-f" => :search,
        "end" => :line_end,
        "shift-end" => :select_to_line_end,
        "up" => :up,
        "down" => :down,
        "backspace" => :backspace,
        "enter" => :enter,
        "cmd-s" => :save,
        "escape" => :close,
      }.freeze

      # Where the two part ways. Emacs carries the motions on Ctrl and
      # Alt; Standard leaves those chords unbound and puts the whole
      # buffer on Ctrl-A, which is what a take driving it must not press
      # for the head of a line. See src/shared/widgets/editor.rs.
      PRESET_KEYS = {
        standard: {
          "ctrl-a" => :select_all,
          "ctrl-home" => :buffer_start,
          "ctrl-end" => :buffer_end,
        },
        emacs: {
          "ctrl-s" => :search,
          "alt-<" => :buffer_start,
          "alt->" => :buffer_end,
          "ctrl-a" => :line_start,
          "ctrl-e" => :line_end,
          "ctrl-k" => :kill_to_end,
        },
      }.freeze

      # `wrap` is how many characters fit on a row, which is what decides
      # how many presses a line costs.
      def initialize(path, width: 40, refuse: false, file: "rules", preset: :standard)
        @path = path
        @width = width
        @refuse = refuse
        @file = file
        @preset = preset
        @lines = File.read(path).split("\n", -1)
        @row = 0
        @col = 0
        @anchor = nil
        @pressed = []
        @overlaid = []
        # The query while the search prompt is up; nil when it is not.
        @query = nil
        @actions = []
        @saved = false
        @closed = false
        @edited = false
      end

      def snapshot = self

      def config_file(*_segments) = @path

      # Puts the cursor on the first line holding the query, from the one
      # it is on and wrapping at the end, the way the editor's own search
      # does. A query nothing holds leaves the cursor where it was.
      def take_match
        wanted = @query.to_s.downcase
        @query = nil
        return if wanted.empty?

        order = (0...@lines.length).map { |offset| (@row + offset) % @lines.length }
        found = order.find { |index| @lines[index].downcase.include?(wanted) }
        return if found.nil?

        @row = found
        @col = @lines[found].downcase.index(wanted) + wanted.length
      end

      def status
        {
          "view" => { "title" => "/INBOX", "rows" => 0, "marked" => 0 },
          "editing" => (@closed ? nil : {
            "file" => @file,
            "line" => @row + 1,
            "column" => @col + 1,
            "lines" => @lines.length,
            "title" => @refuse && @saved ? "line 3: no such action" : "Rules: #{@path} (Cmd-S saves)",
            "edited" => @edited,
          }),
        }
      end

      def wait(_seconds) = nil

      def wait_until(what, timeout: 10.0, interval: 0)
        20.times do
          answer = yield status
          return answer if answer
        end
        raise Demo::Editing::Error, "#{what} did not happen (#{timeout}s, #{interval})"
      end

      def press(*keys, overlay: true)
        keys.flatten.each do |key|
          next if key.to_s.end_with?("ms")

          @pressed << key
          @overlaid << key if overlay
          apply(key)
        end
      end

      def control(*args)
        case args.first.to_s
        when "type" then @query.nil? ? insert(args[1].to_s) : (@query += args[1].to_s)
        when "send-keys", "send-keys-overlay" then press(*args[1..])
        when "status" then status
        end
      end

      private

      # The wrapped rows of the buffer, as `[line, start_column]` pairs.
      def rows
        @lines.flat_map.with_index do |line, index|
          starts = (0...[line.length, 1].max).step(@width).to_a
          starts.map { |start| [index, start] }
        end
      end

      def row_index
        rows.index { |line, start| line == @row && @col >= start && @col < start + @width } ||
          rows.rindex { |line, _| line == @row }
      end

      # What the window makes of a press, and what the press then does. A
      # chord the preset does not carry moves nothing, which is how the
      # window answers it.
      def apply(key)
        action = PRESET_KEYS.fetch(@preset).fetch(key.to_s) { SHARED_KEYS[key.to_s] }
        return if action.nil?

        # The search prompt owns the keyboard while it is up: the key that
        # takes the match closes it on the match, and everything else the
        # take presses there is the query's business, not the buffer's.
        if @query
          @actions << action
          take_match if action == (@preset == :emacs ? :enter : :close)
          return
        end

        @actions << action
        case action
        when :search then @query = ""
        when :buffer_start then drop_selection; @row, @col = 0, 0
        when :buffer_end then drop_selection; @row, @col = last_position
        when :line_start then drop_selection; @col = 0
        when :line_end then drop_selection; @col = @lines[@row].length
        when :select_to_line_end then extend_to(@row, @lines[@row].length)
        when :select_all then @anchor = [0, 0]; @row, @col = last_position
        when :kill_to_end then @lines[@row] = @lines[@row][0, @col]; @edited = true
        when :backspace then take_one_back
        when :down then drop_selection; step(1)
        when :up then drop_selection; step(-1)
        when :enter then break_line
        when :save then @saved = true; @edited = false unless @refuse
        when :close then @closed = true
        end
      end

      def last_position = [@lines.length - 1, @lines[-1].length]

      def extend_to(row, col)
        @anchor ||= [@row, @col]
        @row = row
        @col = col
      end

      def drop_selection = @anchor = nil

      # The selection as its two ends in reading order, or nil when there
      # is none: an anchor the cursor has not moved away from selects
      # nothing.
      def selection
        return nil if @anchor.nil? || @anchor == [@row, @col]

        [@anchor, [@row, @col]].sort
      end

      # Takes the selection out and leaves the cursor where it began.
      def delete_selection
        range = selection
        drop_selection
        return false unless range

        (from_row, from_col), (to_row, to_col) = range
        @lines[from_row] = @lines[from_row][0, from_col] + (@lines[to_row][to_col..] || "")
        @lines.slice!(from_row + 1, to_row - from_row)
        @row = from_row
        @col = from_col
        @edited = true
        true
      end

      def step(delta)
        target = (row_index + delta).clamp(0, rows.length - 1)
        @row, start = rows[target]
        @col = [start, @lines[@row].length].min
      end

      # Backspace at the head of a line joins it to the one above, which is
      # what the editor does; a take that only rewrites a line never gets
      # that far.
      def take_one_back
        return if delete_selection

        if @col.positive?
          @lines[@row] = @lines[@row].dup.tap { _1.slice!(@col - 1) }
          @col -= 1
        elsif @row.positive?
          @col = @lines[@row - 1].length
          @lines[@row - 1] += @lines.delete_at(@row)
          @row -= 1
        end
        @edited = true
      end

      def break_line
        delete_selection
        rest = @lines[@row][@col..] || ""
        @lines[@row] = @lines[@row][0, @col]
        @lines.insert(@row + 1, rest)
        @row += 1
        @col = 0
        @edited = true
      end

      def insert(text)
        delete_selection
        @lines[@row] = @lines[@row].insert(@col, text)
        @col += text.length
        @edited = true
      end

      def written = @lines.join("\n")
    end

    module Helpers
      RULES = <<~RULES
        # Rules act on the messages their query matches.
        is:unread -> file Unread, count folder
        from:notifications@github.com -> file GitHub, mark read and then some more words so that this line is long enough to wrap over several rows in a narrow pane
        from:lists@example.com -> file Lists
      RULES

      def with_rules(text = RULES)
        Dir.mktmpdir("inboxctl-editing-test") do |dir|
          path = File.join(dir, "rules")
          File.write(path, text)
          yield path
        end
      end

      # The window and the library are told the same preset: the window
      # answers the presses that preset carries, and the library presses
      # the ones it holds for it.
      def editor_on(path, name: :rules, preset: :standard, **options)
        window = FakeWindow.new(path, file: FILES.fetch(name)[:status], preset: preset, **options)
        [Editor.new(window, name, preset: preset).tap(&:open), window]
      end

      # Both presets, so a step is tested wherever a take may run it.
      def on_each_preset(&block)
        PRESETS.each_key(&block)
      end

      SETTINGS = <<~SETTINGS
        [ui]
        # The colors the windows are drawn in.
        #   theme = "purple"
        theme = "inboxctl"
        # How the panes are arranged.
        #   layout = "( folders / tags ) | message_list | message"
        # layout = "( folders / tags ) | ( message_list / message )"
      SETTINGS

      GENERATED = <<~GENERATED
        # Generated by inboxctl-generate.

        [[accounts]]
        name = "Personal"
        email_address = "alexander@inboxctl.com"
      GENERATED

      UI_WITHOUT_A_THEME = <<~UI
        [general]
        poll_interval_secs = 300

        [ui]
        block_images = true
      UI

      def with_settings(text = SETTINGS)
        Dir.mktmpdir("inboxctl-settings-test") do |dir|
          path = File.join(dir, "config.toml")
          File.write(path, text)
          yield path
        end
      end
    end

    class FileTest < Minitest::Test
      include Helpers

      def test_a_line_is_found_by_a_string_or_a_pattern
        with_rules do |path|
          editor, = editor_on(path)
          assert_equal 2, editor.line_of("is:unread")
          assert_equal 4, editor.line_of(/^from:lists/)
          assert_nil editor.line_of("nothing here")
        end
      end

      def test_a_line_the_file_does_not_have_is_an_error_rather_than_a_wrong_edit
        with_rules do |path|
          editor, = editor_on(path)
          error = assert_raises(Error) { editor.line_of!("nothing here") }
          assert_includes error.message, "nothing here"
        end
      end

      def test_the_file_is_read_from_the_snapshot_the_take_runs_against
        with_rules do |path|
          editor, = editor_on(path)
          assert_equal path, editor.path
          assert_equal File.read(path).split("\n", -1), editor.lines
        end
      end
    end

    class WalkTest < Minitest::Test
      include Helpers

      # The point of the library: a line that wraps costs more than one
      # press, so counting presses from the file alone falls short.
      def test_a_walk_past_a_wrapped_line_costs_more_presses_than_lines
        with_rules do |path|
          editor, window = editor_on(path, width: 30)
          before = window.pressed.length
          # From the top, so the walk has to cross the long third line.
          editor.go_to_line(4, from: :start)
          assert_equal 4, editor.cursor["line"]
          assert_equal 1, editor.cursor["column"]
          steps = window.pressed[before..].count { %w[up down].include?(_1) }
          assert_operator steps, :>, 3, "a wrapped line costs more than one press"
        end
      end

      def test_a_walk_can_be_asked_to_set_off_from_either_end
        on_each_preset do |preset|
          with_rules do |path|
            editor, window = editor_on(path, width: 200, preset: preset)
            editor.go_to_line(2, from: :end)
            assert_includes window.actions, :buffer_end, "#{preset} sets off from the end"
            assert_equal 2, editor.cursor["line"]
            assert_raises(Error) { editor.go_to_line(2, from: :sideways) }
          end
        end
      end

      def test_a_walk_reaches_every_line_of_the_file
        on_each_preset do |preset|
          with_rules do |path|
            editor, = editor_on(path, width: 25, preset: preset)
            (1..editor.line_count).each do |line|
              editor.go_to_line(line)
              assert_equal line, editor.cursor["line"], "walking to line #{line} under #{preset}"
            end
          end
        end
      end

      def test_a_walk_to_a_line_near_the_end_starts_from_the_end
        on_each_preset do |preset|
          with_rules do |path|
            editor, window = editor_on(path, width: 200, preset: preset)
            editor.go_to_line(editor.line_count)
            assert_includes window.actions, :buffer_end, "#{preset} sets off from the end"
            refute_includes window.actions, :buffer_start
          end
        end
      end

      def test_a_line_outside_the_file_is_refused_before_a_key_is_pressed
        with_rules do |path|
          editor, window = editor_on(path)
          before = window.pressed.length
          assert_raises(Error) { editor.go_to_line(999) }
          assert_raises(Error) { editor.go_to_line(0) }
          assert_equal before, window.pressed.length
        end
      end

      def test_going_to_a_pattern_goes_to_the_line_that_matches_it
        with_rules do |path|
          editor, = editor_on(path, width: 30)
          editor.go_to(/^from:lists/)
          assert_equal 4, editor.cursor["line"]
        end
      end
    end

    class EditTest < Minitest::Test
      include Helpers

      def test_appending_to_a_file_that_ends_in_a_newline_needs_no_break
        # The heredoc ends with a newline, so the last line is empty and is
        # written into where it is.
        with_rules do |path|
          editor, window = editor_on(path)
          editor.append_line("from:Alex -> file VIP/Alex")
          refute_includes window.pressed, "enter"
          assert_equal "from:Alex -> file VIP/Alex", editor.cursor["line"].then { window.send(:written).split("\n").last }
        end
      end

      def test_appending_to_a_file_whose_last_line_has_text_breaks_first
        with_rules("is:unread -> file Unread") do |path|
          editor, window = editor_on(path)
          editor.append_line("from:Alex -> file VIP/Alex")
          assert_includes window.pressed, "enter"
          assert_equal ["is:unread -> file Unread", "from:Alex -> file VIP/Alex"],
                       window.send(:written).split("\n")
        end
      end

      def test_a_line_is_replaced_in_place
        with_rules do |path|
          editor, window = editor_on(path)
          editor.replace_line("is:unread", "is:unread -> file Later")
          assert_equal "is:unread -> file Later", window.send(:written).split("\n")[1]
        end
      end

      def test_a_line_is_inserted_under_the_one_it_names
        with_rules do |path|
          editor, window = editor_on(path)
          editor.insert_after("is:unread", "from:Alex -> file VIP/Alex")
          assert_equal "from:Alex -> file VIP/Alex", window.send(:written).split("\n")[2]
        end
      end
    end

    class SaveTest < Minitest::Test
      include Helpers

      def test_a_save_the_window_took_answers_when_the_buffer_stops_being_edited
        with_rules do |path|
          editor, window = editor_on(path)
          editor.append_line("from:Alex -> file VIP/Alex")
          editor.save
          assert_includes window.pressed, "cmd-s"
        end
      end

      # A rules file that does not parse is written to disk all the same,
      # so the file having changed proves nothing; the header is what says.
      def test_a_save_the_window_refused_is_reported_with_the_reason
        with_rules do |path|
          editor, = editor_on(path, refuse: true)
          editor.append_line("from:Alex -> nonsense")
          error = assert_raises(Error) { editor.save(timeout: 0.2) }
          assert_includes error.message, "no such action"
        end
      end

      def test_closing_waits_for_the_editor_to_be_gone
        with_rules do |path|
          editor, window = editor_on(path)
          editor.close
          assert_includes window.pressed, "escape"
          assert_nil window.status["editing"]
        end
      end
    end

    class SettingTest < Minitest::Test
      include Helpers

      def test_a_setting_is_written_over_the_line_it_is_already_on
        with_settings do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("theme", "violet")
          assert_includes window.send(:written).split("\n"), 'theme = "violet"'
        end
      end

      # `message_list_format` is an array; quoting it would write a
      # setting the window refuses to read.
      def test_a_value_that_is_not_a_string_is_written_without_quotes
        with_settings do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("message_list_format", '["date", "subject"]', table: "ui", quoted: false)
          assert_includes window.send(:written).split("\n"), 'message_list_format = ["date", "subject"]'
        end
      end

      def test_a_setting_the_file_had_commented_out_is_written_uncommented
        with_settings do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("layout", "folders | message")
          lines = window.send(:written).split("\n")
          assert_includes lines, 'layout = "folders | message"'
          refute_includes lines, '# layout = "( folders / tags ) | ( message_list / message )"'
        end
      end

      # The examples a shipped configuration carries are indented under
      # their comment mark, and writing over one of those would leave the
      # setting itself as it was.
      def test_an_example_indented_under_a_comment_is_not_the_line_written_over
        with_settings do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("layout", "folders | message")
          lines = window.send(:written).split("\n")
          assert_includes lines, '#   layout = "( folders / tags ) | message_list | message"'
        end
      end

      # What makes a take of every theme in turn worth watching: the walk
      # to the line is paid once, and the names after it are typed at the
      # speed they are typed at.
      def test_writing_the_same_setting_again_costs_no_walk
        with_settings do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("theme", "dark")
          before = window.actions.length
          editor.set("theme", "purple")
          walked = window.actions[before..].count { %i[up down buffer_start buffer_end].include?(_1) }
          assert_equal 0, walked, "the cursor was already on the line"
          assert_includes window.send(:written).split("\n"), 'theme = "purple"'
        end
      end

      # A recording shows the old value leaving the way a hand takes it
      # out, so the line goes character by character and not in one cut.
      def test_the_value_the_file_carried_is_backspaced_away
        with_settings do |path|
          editor, window = editor_on(path, name: :settings)
          before = window.pressed.length
          editor.set("theme", "violet")
          pressed = window.pressed[before..]
          # The value only: `theme = ` is left standing, the way a person
          # correcting a setting leaves it.
          assert_equal '"inboxctl"'.length, pressed.count("backspace")
          refute_includes window.actions, :kill_to_end
          assert_includes window.send(:written).split("\n"), 'theme = "violet"'
        end
      end

      def test_a_setting_the_file_does_not_carry_is_written_under_the_table_it_belongs_to
        with_settings(UI_WITHOUT_A_THEME) do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("theme", "violet", table: "ui")
          lines = window.send(:written).split("\n")
          assert_equal 'theme = "violet"', lines[lines.index("[ui]") + 1]
          assert_includes lines, "block_images = true"
        end
      end

      # What a configuration written by `inboxctl-generate` looks like: the
      # accounts, and none of the settings a take is here to change.
      def test_a_table_the_file_has_no_header_for_is_written_at_the_end
        with_settings(GENERATED) do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("layout", "folders | message", table: "ui")
          lines = window.send(:written).split("\n")
          assert_equal ["[ui]", 'layout = "folders | message"'], lines.last(2)
          assert_includes lines, 'name = "Personal"'
        end
      end

      def test_a_setting_added_once_is_written_over_the_next_time
        with_settings(UI_WITHOUT_A_THEME) do |path|
          editor, window = editor_on(path, name: :settings)
          editor.set("theme", "violet", table: "ui")
          # The window saves, so the next call reads the line off the file.
          File.write(path, window.send(:written))
          editor.set("theme", "dark", table: "ui")
          lines = window.send(:written).split("\n")
          assert_includes lines, 'theme = "dark"'
          refute_includes lines, 'theme = "violet"'
          assert_equal 1, lines.count("[ui]")
        end
      end

      def test_a_setting_the_file_does_not_carry_is_refused_before_a_key_is_pressed
        with_settings do |path|
          editor, window = editor_on(path, name: :settings)
          before = window.pressed.length
          assert_raises(Error) { editor.set("clock_format", "%H:%M") }
          assert_equal before, window.pressed.length
        end
      end
    end

    class AssignmentTest < Minitest::Test
      def test_a_setting_is_found_written_plainly_or_commented_out
        assert_match Editing.assignment("theme"), 'theme = "inboxctl"'
        assert_match Editing.assignment("theme"), '# theme = "inboxctl"'
        assert_match Editing.assignment("theme"), "theme=\"inboxctl\""
      end

      def test_an_indented_example_and_a_longer_key_are_not_the_setting
        refute_match Editing.assignment("theme"), '#   theme = "purple"'
        refute_match Editing.assignment("theme"), 'theme_of_the_day = "purple"'
        refute_match Editing.assignment("layout"), '# the layout = "a | b"'
      end
    end

    class PresetTest < Minitest::Test
      include Helpers

      # The bug this guards against: Ctrl-A is the head of the line under
      # Emacs and the whole buffer under Standard, so a take that pressed
      # it for the one would type over the file under the other.
      def test_writing_a_setting_leaves_the_rest_of_the_file_where_it_was
        on_each_preset do |preset|
          with_settings do |path|
            editor, window = editor_on(path, name: :settings, preset: preset)
            editor.set("theme", "violet")
            written = window.send(:written)
            assert_includes written.split("\n"), 'theme = "violet"', "written under #{preset}"
            assert_equal File.read(path).lines.length, written.lines.length,
                         "#{preset} kept every other line"
            assert_includes written, "[ui]", "#{preset} kept the table header"
          end
        end
      end

      def test_a_line_is_replaced_under_either_preset
        on_each_preset do |preset|
          with_rules do |path|
            editor, window = editor_on(path, preset: preset)
            editor.replace_line("is:unread", "is:unread -> file Later")
            written = window.send(:written)
            assert_equal "is:unread -> file Later", written.split("\n")[1], "replaced under #{preset}"
            assert_equal File.read(path).lines.length, written.lines.length,
                         "#{preset} lost no line"
          end
        end
      end

      # The overlay says what a viewer would press. The walk is not that:
      # it is how the library finds a line, so a take that draws it puts a
      # `^e` on screen in the middle of a rule being typed.
      def test_the_walk_and_the_motions_it_takes_are_kept_out_of_the_overlay
        on_each_preset do |preset|
          with_rules do |path|
            editor, window = editor_on(path, width: 30, preset: preset)
            editor.go_to_line(3)
            editor.replace_line("is:unread", "is:unread -> file Later")
            motions = PRESETS.fetch(preset).values_at(:buffer_start, :buffer_end, :line_start,
                                                      :line_end, :kill_to_end, :up, :down).flatten
            drawn = window.overlaid & motions
            assert_empty drawn, "#{preset} drew its motions"
            refute_empty window.pressed & motions, "#{preset} pressed no motion at all"
          end
        end
      end

      # What the take is about still is drawn: the shortcut that opened the
      # file, the newline, and the save.
      def test_the_shortcut_the_newline_and_the_save_are_drawn
        on_each_preset do |preset|
          with_rules do |path|
            editor, window = editor_on(path, preset: preset)
            editor.append_line("from:Alex -> file VIP/Alex")
            editor.save
            drawn = window.overlaid
            assert_equal FILES.fetch(:rules)[:keys], drawn.take(2), "#{preset} drew the shortcut"
            assert_includes drawn, PRESETS.fetch(preset).fetch(:save).first, "#{preset} drew the save"
          end
        end
      end

      # The way a person changes a word in a line they can see: search
      # for the part that is wrong, take it back, write the new one. The
      # rest of the line is never touched.
      def test_a_part_of_a_line_is_corrected_where_it_stands
        on_each_preset do |preset|
          with_rules do |path|
            editor, window = editor_on(path, preset: preset)
            before = window.pressed.length
            editor.correct("file Unread", "file Later")
            pressed = window.pressed[before..]
            assert_includes window.send(:written).split("\n"), "is:unread -> file Later, count folder"
            assert_includes pressed, PRESETS.fetch(preset).fetch(:search).first
            assert_equal "file Unread".length, pressed.count("backspace"), preset
          end
        end
      end

      def test_a_word_no_line_holds_is_refused_before_a_key_is_pressed
        with_rules do |path|
          editor, window = editor_on(path)
          before = window.pressed.length
          assert_raises(Error) { editor.correct("file Nowhere", "file Later") }
          assert_empty window.pressed[before..]
        end
      end

      # A walk of one press per wrapped row is what the search replaces:
      # the file stops scrolling past on screen, and a long file costs the
      # same as a short one.
      def test_a_line_is_reached_with_the_editors_own_search
        on_each_preset do |preset|
          with_rules do |path|
            editor, window = editor_on(path, width: 30, preset: preset)
            editor.go_to_line(4)
            assert_equal 4, editor.cursor["line"], "the line under #{preset}"
            assert_equal 1, editor.cursor["column"], "the column under #{preset}"
            assert_includes window.pressed, PRESETS.fetch(preset).fetch(:search).first
            walked = window.pressed.count { %w[up down].include?(_1) }
            assert_operator walked, :<=, 1, "#{preset} walked #{walked} rows"
          end
        end
      end

      # Two lines the same carry no head that names one of them, so the
      # take walks, which arrives whatever the file holds.
      def test_a_line_no_search_can_name_is_walked_to
        repeated = "is:unread -> file Later\n" * 3
        on_each_preset do |preset|
          with_rules(repeated) do |path|
            editor, = editor_on(path, width: 30, preset: preset)
            editor.go_to_line(3)
            assert_equal 3, editor.cursor["line"], "the line under #{preset}"
          end
        end
      end

      def test_a_walk_leaves_the_cursor_at_the_head_of_the_line_under_either_preset
        on_each_preset do |preset|
          with_rules do |path|
            editor, = editor_on(path, width: 30, preset: preset)
            editor.go_to_line(3)
            assert_equal 3, editor.cursor["line"], "the line under #{preset}"
            assert_equal 1, editor.cursor["column"], "the column under #{preset}"
          end
        end
      end
    end

    # Which preset a take runs under is read from the settings file the
    # window opened, the way the application reads it.
    class PresetOfTest < Minitest::Test
      # Stands in for a snapshot: all the reading needs is where a file of
      # the configuration home lives.
      Home = Struct.new(:dir) do
        def config_file(*segments) = File.join(dir, *segments)
      end

      def with_settings_saying(text)
        Dir.mktmpdir("inboxctl-preset-test") do |dir|
          path = File.join(dir, *FILES[:settings][:path])
          FileUtils.mkdir_p(File.dirname(path))
          File.write(path, text)
          yield Home.new(dir)
        end
      end

      def test_a_configuration_that_names_no_editor_runs_the_standard_preset
        with_settings_saying(%([ui]\ntheme = "inboxctl"\n)) do
          assert_equal :standard, Editing.preset_of(_1)
        end
      end

      def test_the_names_the_documentation_gives_the_built_in_editors_are_read
        {
          "internal-standard" => :standard,
          "internal-emacs" => :emacs,
          # The spelling earlier releases wrote.
          "emacs-internal" => :emacs,
          "" => :standard,
        }.each do |named, preset|
          with_settings_saying(%([general]\neditor = "#{named}"\n)) do
            assert_equal preset, Editing.preset_of(_1), named
          end
        end
      end

      def test_an_editor_line_that_is_commented_out_is_not_the_setting
        with_settings_saying(%([general]\n# editor = "internal-emacs"\n)) do
          assert_equal :standard, Editing.preset_of(_1)
        end
      end

      # A file handed to a program of its own is not this library's to
      # drive: a take that pressed the window's keys at it would type into
      # whatever had the keyboard.
      def test_an_editor_of_ones_own_is_refused
        with_settings_saying(%([general]\neditor = "kak"\n)) do |home|
          error = assert_raises(Error) { Editing.preset_of(home) }
          assert_includes error.message, "kak"
        end
      end
    end

    class VocabularyTest < Minitest::Test
      def test_every_editable_file_names_the_keys_that_open_it_and_where_it_lives
        FILES.each do |name, spec|
          assert_equal 2, spec[:keys].length, "#{name} is opened by two keys"
          assert_equal "c", spec[:keys].first, "#{name} opens under the c prefix"
          refute_empty spec[:path], "#{name} says where it lives"
          refute_empty spec[:status], "#{name} says what status calls it"
        end
      end

      def test_a_file_the_application_does_not_edit_is_refused
        assert_raises(Error) { Editor.new(nil, :mailboxes) }
      end
    end
  end
end
