#!/usr/bin/env ruby
# frozen_string_literal: true

# Driving the application's own editor from a demo.
#
# The three files the application edits are opened by a shortcut, walked
# with the cursor, changed by typing, and saved with Cmd-S. This library
# does all four against a running window, so a take can show a rule being
# written the way a person writes one.
#
#     Demo::Scene.live("Add a rule for Alex") do |session|
#       rules = Demo::Editing.open(session, :rules, typist: TYPIST)
#       rules.append_line("from:Alex -> file VIP/Alex")
#       rules.save
#       rules.close
#     end
#
# Finding a line is the part that needs the window. The editor's Down moves
# by wrapped row, so a long line takes several presses and a short one
# takes a single press, and no count worked out from the file on disk can
# say how many. `line_of` finds the line in the file, and `go_to_line`
# walks to it while reading the cursor back over the control socket after
# each step, which arrives at the line asked for whatever the text does.
#
# The file itself is read from the snapshot the take is running against, so
# `line_of(/Alex/)` is answered against the very bytes the window opened.

require_relative "typing"

module Demo
  module Editing
    # The files the application opens in its own editor: the two keys that
    # open each, where it is written under the configuration home, and the
    # word `status` calls it.
    FILES = {
      rules: {
        keys: %w[c r],
        path: %w[inboxctl rules],
        status: "rules",
      },
      display_rules: {
        keys: %w[c d],
        path: %w[inboxctl display-rules],
        status: "display rules",
      },
      settings: {
        keys: %w[c c],
        path: %w[inboxctl config.toml],
        status: "settings",
      },
    }.freeze

    # The editor's own movement keys, in each of the two presets the
    # built-in editor ships with; `[general] editor` says which one the
    # window is running. The Emacs chords are unbound under Standard, and
    # one of them is worse than unbound: Ctrl-A takes the whole buffer
    # there, so a take that pressed it for the head of a line would type
    # over the file. See src/shared/widgets/editor.rs and docs/editor.md.
    #
    # Every entry is a list of presses, so a step one preset makes with a
    # single chord and the other reaches in two reads the same to a
    # scenario.
    PRESETS = {
      standard: {
        buffer_start: %w[ctrl-home],
        buffer_end: %w[ctrl-end],
        # Ctrl-F opens the search; Escape leaves the cursor on the match
        # it is standing on.
        search: %w[ctrl-f],
        take_match: %w[escape],
        line_start: %w[home],
        line_end: %w[end],
        # Standard has no kill: the rest of the line is selected and the
        # selection is taken out with Backspace.
        kill_to_end: %w[shift-end backspace],
        up: %w[up],
        down: %w[down],
        save: %w[cmd-s],
        close: %w[escape],
      },
      emacs: {
        buffer_start: %w[alt-<],
        buffer_end: %w[alt->],
        # Ctrl-S opens the search; Enter accepts the position. Escape
        # would put the cursor back where it set off from.
        search: %w[ctrl-s],
        take_match: %w[enter],
        line_start: %w[ctrl-a],
        line_end: %w[ctrl-e],
        kill_to_end: %w[ctrl-k],
        up: %w[up],
        down: %w[down],
        save: %w[cmd-s],
        close: %w[escape],
      },
    }.freeze

    # What the `[general] editor` line names, for the values that keep the
    # window's own editor. Every other value hands the file to a program
    # of its own, which this library cannot drive.
    BUILT_IN = {
      "" => :standard,
      "internal-standard" => :standard,
      "standard-internal" => :standard,
      "internal-emacs" => :emacs,
      "emacs-internal" => :emacs,
    }.freeze

    class Error < StandardError; end

    # A file open in the window's editor.
    class Editor
      attr_reader :session, :name, :typist, :preset

      def initialize(session, name, typist: nil, overlay: true, preset: nil)
        @spec = FILES.fetch(name) { raise Error, "no such editable file: #{name}" }
        @session = session
        @name = name
        @typist = typist
        @overlay = overlay
        @preset = preset || Editing.preset_of(session.snapshot)
        @keys = PRESETS.fetch(@preset) { raise Error, "no such binding preset: #{@preset}" }
      end

      # The presses one step takes under the preset this window is running.
      def keys(step) = @keys.fetch(step)

      # Where the file lives in the snapshot this take is running against.
      def path = session.snapshot.config_file(*@spec[:path])

      # The file as the window opened it. Read fresh every time, so a call
      # after `save` sees what was written.
      def lines
        File.exist?(path) ? File.read(path).split("\n", -1) : []
      end

      # The 1-based number of the first line matching `pattern`, or nil.
      # `pattern` is a Regexp or a string to look for anywhere in the line.
      def line_of(pattern)
        matcher = pattern.is_a?(Regexp) ? pattern : Regexp.new(Regexp.escape(pattern))
        index = lines.index { matcher.match?(_1) }
        index && index + 1
      end

      # The same, and an error when the file has no such line: a take that
      # went on to edit the wrong line would look like it worked.
      def line_of!(pattern)
        line_of(pattern) or raise Error, "#{path} has no line matching #{pattern.inspect}"
      end

      # Presses the shortcut and waits for the editor to be the thing the
      # window is showing.
      def open
        press(*@spec[:keys])
        session.wait_until("the #{@spec[:status]} editor opening") do |status|
          status.dig("editing", "file") == @spec[:status]
        end
        self
      end

      # Where the cursor is: `line`, `column`, `lines`, `title`, `edited`.
      def cursor
        session.status["editing"] or raise Error, "no file is open in the editor"
      end

      def line_count = cursor["lines"]

      def go_to_start
        move(*keys(:buffer_start))
        self
      end

      def go_to_end
        move(*keys(:buffer_end))
        self
      end

      def line_start
        move(*keys(:line_start))
        self
      end

      def line_end
        move(*keys(:line_end))
        self
      end

      # Jumps to the line `text` is on with the editor's own search, and
      # says whether it arrived.
      #
      # The search is what a reader would use to find a line, and it is
      # one press and a word against a walk of one press per wrapped row:
      # the take stops crawling down the file on screen. It searches
      # literal text and stops at the first match from the cursor, so the
      # caller says what it expected to find and this checks the line it
      # arrived on before anything is typed over it.
      def find_line(target, text)
        press(*keys(:search))
        type(text)
        press(*keys(:take_match))
        cursor["line"] == target
      end

      # Puts the cursor at the start of line `target`, counting from 1.
      #
      # Walks from one end and reads the line back after each step. One
      # Down moves one wrapped row, which is at most one line, so pressing
      # the difference can never go past the target; repeating until the
      # numbers agree arrives exactly, however the text wraps.
      #
      # `from:` is which end to set off from: `:nearest` keeps the walk
      # short, and `:start` or `:end` is for a take that wants the file
      # scrolling past on the way.
      def go_to_line(target, from: :nearest, query: nil)
        held = cursor
        raise Error, "line #{target} is past the end of #{path}" if target > held["lines"]
        raise Error, "there is no line #{target}" if target < 1

        # A file the search cannot name a line in still gets the walk
        # below, which arrives whatever the text does.
        if from == :nearest && (found = query || search_text(target)) && find_line(target, found)
          line_start
          return self
        end

        case from
        when :start then go_to_start
        when :end then go_to_end
        when :nearest then target <= held["lines"] / 2 ? go_to_start : go_to_end
        else raise Error, "a walk starts from :start, :end or :nearest; #{from.inspect} is none of them"
        end
        walk_to(target)
        line_start
        self
      end

      # Finds the line matching `pattern` in the file and goes to it.
      def go_to(pattern, from: :nearest) = go_to_line(line_of!(pattern), from: from)

      # What to search for to reach line `target`: the shortest head of
      # the line that no other line of the file carries, so the first
      # match is that line wherever the cursor set off from. Nil when the
      # line is blank, or when every head of it appears somewhere else.
      #
      # Short matters twice over: the query is typed on screen, and a
      # query as long as the line would cost more presses than the walk it
      # replaces. Case is ignored, which is the stricter of the two
      # readings the editor gives a query.
      SEARCH_HEADS = [12, 20, 28].freeze

      def search_text(target)
        held = lines
        wanted = held[target - 1].to_s.strip
        return nil if wanted.empty?
        others = held.each_with_index.reject { |_, index| index == target - 1 }.map { _1.first.downcase }
        [*SEARCH_HEADS, wanted.length].map { wanted[0, _1] }.uniq
          .find { |query| others.none? { _1.include?(query.downcase) } }
      end

      # Types `text` at the cursor, at a hand's pace when a typist was
      # given and as one burst when none was.
      #
      # The typist is not reset: its stream carries on from whatever it has
      # written so far, so a line typed into the editor has the same hand
      # behind it as the rest of the take.
      def type(text)
        if typist
          before = typist.commands.length
          typist.type(text)
          (typist.commands[before..] || []).each { session.control(*_1) }
        else
          session.control("type", text)
        end
        self
      end

      # Takes `count` characters back with the backspace key, at the beat
      # the typist takes them back at and in one burst when there is none.
      #
      # A line the take is about to write again goes this way instead of
      # being cut with one press: a recording shows the old value leaving
      # the way a hand would take it out.
      def backspace(count)
        return self if count <= 0

        if typist
          before = typist.commands.length
          typist.backspace(count)
          (typist.commands[before..] || []).each { session.control(*_1) }
        else
          press(*Array.new(count, "backspace"))
        end
        self
      end

      # Adds `text` as a new last line.
      #
      # The buffer end is where Alt-> arrives, and the column there says
      # whether the last line already holds anything: an empty one is
      # written into, and a line with text on it gets a newline first.
      def append_line(text)
        go_to_end
        press("enter") if cursor["column"] > 1
        type(text)
        self
      end

      # Puts `text` on a new line under the one matching `pattern`.
      def insert_after(pattern, text)
        go_to(pattern)
        line_end
        press("enter")
        type(text)
        self
      end

      # Replaces the line matching `pattern` with `text`.
      def replace_line(pattern, text)
        go_to(pattern)
        move(*keys(:kill_to_end))
        type(text)
        self
      end

      # Writes `key = "value"` in the file, wherever that key belongs.
      #
      # A file that already names the key, commented out or not, has that
      # line backspaced away and written again. A file that does not gets
      # the setting written under `[table]`, and the table itself when the
      # file has no such header: a configuration written by
      # `inboxctl-generate` carries the accounts and nothing else, and the
      # defaults it leaves out are the very ones a take is here to change.
      #
      # The walk to the line is skipped when the cursor is already on it,
      # so a take that writes the same key over and over, one theme after
      # another, pays for the walk once and types the rest at speed.
      #
      # `quoted: false` types the value as written, for the settings whose
      # value is not a string: `message_list_format` is an array of field
      # names, and quoting it would write a setting the window refuses.
      def set(key, value, table: nil, quoted: true)
        written = quoted ? %("#{value}") : value.to_s
        target = line_of(Editing.assignment(key))
        held = target ? lines[target - 1] : nil
        # The head of a line already written plainly: `key = `, up to
        # where its value starts. A line the file carries commented out
        # has no head worth keeping, and is written again whole.
        head = held&.[](/\A#{Regexp.escape(key)}\s*=\s*/)
        if head
          go_to_line(target, query: key) unless cursor["line"] == target
          line_end
          # Only the value is taken back. `key = ` stays on screen, which
          # is the difference between correcting a setting and writing the
          # line again. The cursor says how long the line is: a take that
          # writes the same setting twice has a buffer the file on disk
          # has yet to catch up with, and the head is the one part of the
          # line this never rewrites.
          backspace([cursor["column"] - 1 - head.length, 0].max)
          type(written)
          return self
        end

        if target
          go_to_line(target, query: key) unless cursor["line"] == target
          line_end
          backspace(cursor["column"] - 1)
        else
          raise Error, "#{path} has no #{key} line and no table was named" if table.nil?

          open_a_line_for(table)
        end
        type("#{key} = #{written}")
        self
      end

      # Puts `replace` where `find` stands, by searching for `find` and
      # taking it back.
      #
      # This is how a person changes a word in a line they can see: search
      # for the part that is wrong, and correct it. The editor leaves the
      # cursor at the end of the match it took, so the text goes back
      # under the same backspaces a hand would use.
      def correct(find, replace)
        target = line_of(find) or raise Error, "#{path} has no line holding #{find.inspect}"
        press(*keys(:search))
        type(find)
        press(*keys(:take_match))
        held = cursor
        unless held["line"] == target
          raise Error, "the search for #{find.inspect} stopped on line #{held["line"]}; #{target} is the one holding it"
        end

        backspace(find.length)
        type(replace)
        self
      end

      def press(*keys)
        session.press(*keys, overlay: @overlay)
        self
      end

      # A press that moves the cursor or takes text back, kept out of the
      # key overlay.
      #
      # The overlay says what a viewer would press to get the same result,
      # and none of these are that: Ctrl-E and its neighbours are how this
      # library walks to a line whose wrapped height it cannot know. Drawn,
      # they put a `^e` on screen in the middle of a rule being typed. What
      # the take is about, the shortcut that opens the file and the save,
      # still goes through `press`.
      def move(*keys)
        session.press(*keys, overlay: false)
        self
      end

      def wait(seconds)
        session.wait(seconds)
        self
      end

      # Cmd-S, and then a check that it was taken.
      #
      # A rules file that does not parse is written to disk all the same,
      # marked and unapplied, so the file having changed proves nothing.
      # The header is what says: on a refusal it is replaced by the parse
      # error, and the buffer stays edited.
      def save(timeout: 10.0)
        press(*keys(:save))
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + timeout
        loop do
          held = cursor
          raise Error, "the window refused the save: #{held["title"]}" if refused?(held["title"])
          return self unless held["edited"]

          if Process.clock_gettime(Process::CLOCK_MONOTONIC) > deadline
            raise Error, "the editor did not answer Cmd-S within #{timeout}s"
          end

          sleep 0.1
        end
      end

      # Escape, and then a check that the editor closed.
      def close
        press(*keys(:close))
        session.wait_until("the editor closing") { _1["editing"].nil? }
        self
      end

      private

      # Leaves the cursor on an empty line under `[table]`, writing the
      # header first when the file has none.
      #
      # A table added this way goes at the end of the buffer, which is
      # where a TOML table may always be added: the keys under it are the
      # ones this file did not carry, so no earlier header can claim them.
      def open_a_line_for(table)
        header = lines.index { _1.strip == "[#{table}]" }
        if header
          go_to_line(header + 1)
          line_end
          press("enter")
          return
        end

        go_to_end
        press("enter") if cursor["column"] > 1
        type("[#{table}]")
        press("enter")
      end

      # The header a file carries while it is open and well: the path, and
      # what Cmd-S does. A parse error replaces the whole line.
      def refused?(title) = !title.to_s.include?(path)

      # How many rounds a walk may take before it is called stuck. A round
      # crosses at least one wrapped row, and no file worth walking has
      # this many.
      ROUNDS = 1000

      # Presses Down (or Up) until the cursor reports the line asked for.
      #
      # One press moves one wrapped row, which is at most one line, so
      # pressing the difference can never go past the target; repeating
      # closes whatever the wrapping added. A long line therefore takes
      # several rounds, one per row it occupies. The rest between presses
      # is what makes the walk read as a cursor moving instead of a jump.
      #
      # The walk stops when a round moves the cursor nowhere. That is the
      # end of the buffer, and it is the only way this can fail to arrive:
      # every other round crosses a row.
      def walk_to(target, gap: 0.05)
        was = nil
        ROUNDS.times do
          held = cursor
          return if held["line"] == target

          here = [held["line"], held["column"]]
          raise Error, "the cursor stopped at line #{here.first} of #{path}" if here == was

          was = here
          step = held["line"] < target ? keys(:down) : keys(:up)
          move(*repeated(step, (held["line"] - target).abs, gap))
        end
        raise Error, "walking to line #{target} of #{path} did not get there"
      end

      # `step` `count` times, with a rest written between the presses.
      def repeated(step, count, gap)
        presses = []
        count.times do |index|
          presses << Typing.duration(gap) if index.positive?
          presses.concat(step)
        end
        presses
      end
    end

    module_function

    # The line a `key = value` setting is written on: the key at the head
    # of the line, or with a comment mark in front of it. The examples a
    # shipped configuration carries are indented under their comment mark,
    # so this passes them by and finds the setting itself.
    def assignment(key)
      /\A(?:#[ \t]?)?#{Regexp.escape(key)}\s*=/
    end

    # The `[general] editor` line of a settings file, or "" when the file
    # has none. The application reads the same line; see src/settings/config.rs.
    def editor_line(path)
      return "" unless File.exist?(path)

      File.read(path)[/^[ \t]*editor[ \t]*=[ \t]*"([^"]*)"/, 1].to_s.strip
    end

    # Which binding preset the window running against `snapshot` opens its
    # editor with. The keys of the two presets barely overlap, so a take
    # that guessed would edit the wrong thing and look like it worked.
    def preset_of(snapshot)
      named = editor_line(snapshot.config_file(*FILES[:settings][:path]))
      BUILT_IN.fetch(named) do
        raise Error, "[general] editor is #{named.inspect}, which opens the file in a program of its own"
      end
    end

    # Opens `name` in the window's editor and hands back the editor.
    def open(session, name, typist: nil, overlay: true, preset: nil)
      Editor.new(session, name, typist: typist, overlay: overlay, preset: preset).open
    end
  end
end
