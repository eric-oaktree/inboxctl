#!/usr/bin/env ruby
# frozen_string_literal: true

# A typist for demo recordings.
#
# A recording of a mail client is watched by a person, and text that appears
# at a fixed interval reads as a form a machine is completing. This
# library writes the keystrokes a hand would make instead: a beat that
# wanders, a rest after a word and a longer one after a sentence, a pause
# before a line someone had to think of, and the occasional wrong key
# followed by the backspaces that take it back.
#
# Every one of those decisions comes from a seeded generator of this file's
# own, never from `rand`. The same seed and the same calls produce the same
# keystrokes on any machine and any Ruby, so a take that has to be recorded
# twice, at a different size or with the overlay turned on, types the second
# time exactly as it typed the first.
#
# What comes out is the CLI's own argument syntax, the same lines
# `dev/demo_session.rb` plays:
#
#     require_relative "demo/typing"
#
#     typist = Demo::Typing::Typist.new(seed: 1979, wpm: 72, error_rate: 0.03)
#     typist.type("you@email.com")
#     typist.press("tab", "tab")
#     typist.type("Hello, this is a note.")
#     puts typist.to_script
#
#     # => send-keys y 224ms o 216ms u 152ms @ 137ms e 190ms ...
#
# `commands` gives the same thing as argument arrays, ready for `system`,
# and `play` runs them through `inboxctl-cli` against a socket.
#
# Run this file to print a script:
#
#     ruby dev/demo/typing.rb --seed 1979 --wpm 72 --errors 0.03 "Hello there."

require "shellwords"

module Demo
  module Typing
    # SplitMix64, specified here as arithmetic, which is what makes a seed
    # mean the same thing in ten years as it means today. Ruby's own
    # `Random` takes a seed too, but its stream is an implementation detail
    # and may move under a take.
    class Rng
      MASK = (1 << 64) - 1
      GAMMA = 0x9e37_79b9_7f4a_7c15

      def initialize(seed)
        @state = Typing.seed_value(seed) & MASK
      end

      def next_u64
        @state = (@state + GAMMA) & MASK
        z = @state
        z = ((z ^ (z >> 30)) * 0xbf58_476d_1ce4_e5b9) & MASK
        z = ((z ^ (z >> 27)) * 0x94d0_49bb_1331_11eb) & MASK
        z ^ (z >> 31)
      end

      # A number in [0, 1).
      def float
        next_u64.fdiv(1 << 64)
      end

      def below(bound)
        next_u64 % bound
      end

      def between(low, high)
        low + ((high - low) * float)
      end

      def chance(probability)
        value = float
        probability.positive? && value < probability
      end

      def pick(list)
        list[below(list.length)]
      end

      # Box-Muller, for a wobble that clusters around the beat instead of
      # spreading evenly across a range the way a hand never does.
      def gaussian
        u1 = float
        u1 = Float::MIN if u1.zero?
        Math.sqrt(-2.0 * Math.log(u1)) * Math.cos(2.0 * Math::PI * float)
      end
    end

    # A string seed hashes to a number, so a take can carry a name. FNV-1a
    # because `String#hash` is salted per process and would give a
    # different movie every run.
    def self.seed_value(seed)
      return seed.to_i if seed.is_a?(Integer)

      seed.to_s.each_byte.reduce(0xcbf2_9ce4_8422_2325) do |hash, byte|
        ((hash ^ byte) * 0x1000_0000_01b3) & Rng::MASK
      end
    end

    # The rhythm the typist keeps, and how often it breaks.
    #
    # Every duration is in seconds; a pair is a range drawn from evenly.
    class Style
      DEFAULTS = {
        # Words per minute at five characters a word, which is how typing
        # speed is quoted. 65 is an office hand; 100 is a fast one.
        wpm: 65.0,
        # How far the beat wanders, as the spread of a log-normal factor on
        # each interval. 0 types metronomically.
        variation: 0.34,
        # Extra rest after a word, after a clause, after a sentence, and
        # after a line, in seconds at QUOTED_WPM. They scale with the beat,
        # so a hand asked for twice the speed takes half as long over a
        # space as well as over a letter.
        after_word: 0.055,
        after_clause: 0.14,
        after_sentence: 0.32,
        after_line: 0.18,
        # A capital costs the hand a shift.
        capital_effort: 1.2,
        # Wrong keys per character, and what happens after one.
        error_rate: 0.02,
        # The share of wrong keys that are only noticed a few characters on.
        late_notice: 0.3,
        # How long the eye takes to catch a wrong key, and the beat of the
        # backspaces that follow. The eye is the eye at any speed; the
        # backspaces are keystrokes and scale with the beat.
        reaction: [0.16, 0.5],
        backspace: [0.05, 0.13],
        # Pauses before a word, as someone works out what to write next.
        hesitation_rate: 0.04,
        hesitation: [0.3, 1.1],
        # Whether presses are drawn on screen.
        overlay: false,
        # How many presses one `send-keys` line carries, and the pause that
        # is long enough to be written as a `wait` of its own instead.
        keys_per_command: 20,
        wait_threshold: 1.0,
      }.freeze

      DEFAULTS.each_key { |name| attr_reader(name) }

      def initialize(**options)
        unknown = options.keys - DEFAULTS.keys
        raise ArgumentError, "unknown typing option: #{unknown.join(", ")}" unless unknown.empty?

        DEFAULTS.merge(options).each do |name, value|
          instance_variable_set("@#{name}", value)
        end
        raise ArgumentError, "wpm must be above zero" unless @wpm.to_f.positive?
        raise ArgumentError, "keys_per_command must be at least 1" if @keys_per_command < 1
      end

      # The speed the rests above are quoted at. A style asked for another
      # one keeps their shape and takes them at that speed.
      QUOTED_WPM = 65.0

      # The mean rest between two characters, in seconds.
      def interval
        60.0 / (wpm.to_f * 5.0)
      end

      # What the quoted rests are multiplied by at this speed.
      #
      # Without this, wpm buys less and less the higher it is asked to go:
      # the gaps between letters shrink and the rests around words do not,
      # until a line is mostly the parts that never move. A hand that types
      # twice as fast crosses a space twice as fast too.
      def beat
        interval / (60.0 / (QUOTED_WPM * 5.0))
      end

      def with(**options)
        Style.new(**to_h.merge(options))
      end

      def to_h
        DEFAULTS.keys.to_h { |name| [name, public_send(name)] }
      end
    end

    # Where a finger arrives when it misses, by row and column on a US
    # keyboard. A miss that produces a letter from the far side of the board
    # reads as a scripted mistake; a neighbour reads as a hand.
    ROWS = [
      "`1234567890-=",
      "qwertyuiop[]",
      "asdfghjkl;'",
      "zxcvbnm,./",
    ].freeze

    NEIGHBOURS = begin
      map = Hash.new { |hash, key| hash[key] = [] }
      ROWS.each_with_index do |row, r|
        row.each_char.with_index do |c, i|
          map[c] << row[i - 1] if i.positive?
          map[c] << row[i + 1] if i + 1 < row.length
          [r - 1, r + 1].each do |other|
            next unless other.between?(0, ROWS.length - 1)

            # The rows are staggered, so the key above covers two columns.
            [i - 1, i].each do |j|
              next unless j.between?(0, ROWS[other].length - 1)

              map[c] << ROWS[other][j]
            end
          end
        end
      end
      map.transform_values(&:freeze).freeze
    end

    # The keys `send-keys` gives a name of their own.
    NAMED = { " " => "space", "\n" => "enter", "\t" => "tab" }.freeze

    # A wrong key, and what it takes to undo it.
    SLIPS = %i[neighbour double transpose].freeze

    # Writes the keystrokes and collects them as commands.
    #
    # The generator advances once per decision, in the order the calls are
    # made, so a script that gains a line at the top types differently below
    # it. That is the point: the seed names a whole session.
    class Typist
      attr_reader :style, :seed, :commands

      # `Typist.new(seed: 7, wpm: 80)` builds the style from the options;
      # `Typist.new(seed: 7, style: style)` takes one already made, which is
      # how two typists share a rhythm and differ only in their seed.
      def initialize(seed: 0, style: nil, **options)
        @seed = seed
        @style = style || Style.new(**options)
        reset
      end

      # Back to the first keystroke of the take, with nothing typed.
      def reset(seed: @seed)
        @seed = seed
        @rng = Rng.new(seed)
        @commands = []
        @seconds = 0.0
        self
      end

      # How long the script written so far takes to play, in seconds. What
      # a recording is planned around.
      def seconds
        @seconds
      end

      # The keystrokes for `text`, as `[:key, spec]` and `[:pause, seconds]`
      # events. `type` is this plus the grouping into commands; this is here
      # for a script that wants to place the presses itself.
      def keystrokes(text)
        events = []
        chars = text.chars
        index = 0
        while index < chars.length
          index = write_character(events, chars, index)
        end
        events
      end

      # Type `text` at a hand's pace, wrong keys and all.
      def type(text)
        emit(keystrokes(text))
      end

      # Press keys by name, resting between them the way typed characters
      # rest: `press("cmd-n")`, `press("tab", "tab")`, `press("escape")`.
      def press(*keys)
        events = []
        keys.flatten.each_with_index do |key, position|
          events << [:pause, rest_after("a")] if position.positive?
          events << [:key, key.to_s]
        end
        emit(events)
      end

      # `count` backspaces, at the beat a hand takes characters back at,
      # which is quicker than the one it types them at.
      def backspace(count)
        return self if count <= 0

        events = []
        backspaces(events, count)
        emit(events)
      end

      # A rest of a named length, for the beats a script places by hand:
      # the moment a window opens, or the one before a screenshot.
      def wait(duration)
        add_command(["wait", Typing.duration(duration)])
        @seconds += duration
        self
      end

      # Any other line of the CLI's vocabulary, kept in order with the
      # typing: `command("screenshot", "demo.png")`.
      def command(*args)
        add_command(args.flatten.map(&:to_s))
        self
      end

      # The commands as one script, one line per command, quoted so that
      # `Shellwords.split` gives the arguments back.
      def to_script
        @commands.map { |args| Shellwords.join(args) }.join("\n") + "\n"
      end

      # Play the script at a running demo build. `cli` is the path to
      # `inboxctl-cli` and `sock` the socket the window listens on; the
      # block, if given, is told each line as it goes.
      def play(cli:, sock: nil, runner: nil)
        runner ||= ->(args) { system(*args, exception: true) }
        @commands.each do |args|
          line = Shellwords.join(args)
          yield line if block_given?
          runner.call([cli, *(sock ? ["--sock", sock] : []), *args])
        end
        self
      end

      private

      # `send-keys` follows whatever `overlay` last said, so a typist told
      # not to draw has to say so: the quiet spelling forces the overlay
      # off whatever is standing. Typing a folder name is one press per
      # letter, and marking those buries the window under plates.
      def send_keys_name
        @style.overlay ? "send-keys-overlay" : "send-keys-quiet"
      end

      # One character, or the whole detour a wrong key sends the hand on.
      # Answers the index to carry on from.
      def write_character(events, chars, index)
        c = chars[index]
        if word_start?(chars, index) && typeable?(c) && @rng.chance(@style.hesitation_rate)
          events << [:pause, @rng.between(*@style.hesitation)]
        end
        unless typeable?(c) && @rng.chance(@style.error_rate)
          type_character(events, c)
          return index + 1
        end
        slip(events, chars, index)
      end

      def slip(events, chars, index)
        case @rng.pick(SLIPS)
        when :transpose then transpose(events, chars, index)
        when :double then double(events, chars, index)
        else wrong_key(events, chars, index)
        end
      end

      # The neighbouring key, caught either at once or a few characters on,
      # by which time the correction costs a run of backspaces.
      def wrong_key(events, chars, index)
        c = chars[index]
        wrong = neighbour_of(c)
        return double(events, chars, index) if wrong.nil?

        type_character(events, wrong)
        carried = if @rng.chance(@style.late_notice)
                    chars[(index + 1), 1 + @rng.below(3)].to_a.take_while { typeable?(_1) }
                  else
                    []
                  end
        carried.each { type_character(events, _1) }
        notice(events)
        backspaces(events, carried.length + 1)
        type_character(events, c)
        carried.each { type_character(events, _1) }
        index + 1 + carried.length
      end

      # The key held a moment too long.
      def double(events, chars, index)
        c = chars[index]
        type_character(events, c)
        type_character(events, c)
        notice(events)
        backspaces(events, 1)
        index + 1
      end

      # The next character arriving first, which is the mistake a fast hand
      # makes most.
      def transpose(events, chars, index)
        following = chars[index + 1]
        return wrong_key(events, chars, index) unless typeable?(following) && following != chars[index]

        type_character(events, following)
        type_character(events, chars[index])
        notice(events)
        backspaces(events, 2)
        type_character(events, chars[index])
        type_character(events, following)
        index + 2
      end

      def notice(events)
        events << [:pause, @rng.between(*@style.reaction)]
      end

      def backspaces(events, count)
        count.times do
          events << [:key, "backspace"]
          events << [:pause, @rng.between(*@style.backspace) * @style.beat]
        end
      end

      def type_character(events, c)
        events << [:key, key_for(c)]
        events << [:pause, rest_after(c)]
      end

      def key_for(c)
        NAMED.fetch(c, c)
      end

      # A character the typist can miss: one it presses a key for, and one
      # whose neighbours are on the same board.
      def typeable?(c)
        !c.nil? && !NAMED.key?(c) && c != "\r" && c.ord > 0x20 && c.ord < 0x7f
      end

      def neighbour_of(c)
        # A key the board does not carry, a shifted symbol among them, has no
        # neighbour to miss it with; the caller mistypes it another way.
        options = NEIGHBOURS.fetch(c.downcase, [])
        return nil if options.empty?

        near = @rng.pick(options)
        c == c.upcase && c != c.downcase ? near.upcase : near
      end

      def word_start?(chars, index)
        index.zero? || [" ", "\n", "\t"].include?(chars[index - 1])
      end

      # How long the hand rests after `c` before the next key.
      #
      # The rests around words are quoted at `QUOTED_WPM` and taken at this
      # style's beat, so they stay the same share of a line however fast it
      # is typed.
      def rest_after(c)
        beat = @style.beat
        seconds = @style.interval * wobble
        seconds += @style.after_word * beat if c == " "
        seconds += @style.after_clause * beat if ",;:".include?(c)
        seconds += @style.after_sentence * beat if ".!?".include?(c)
        seconds += @style.after_line * beat if c == "\n"
        seconds *= @style.capital_effort if c.match?(/[[:upper:]]/)
        seconds
      end

      # A log-normal factor on the beat: mostly close to it, occasionally
      # slow, never instant.
      #
      # A log-normal draw averages above its own median, so the half of
      # the subtraction that is not the draw is what keeps the average on
      # the beat. Without it a hand told to wander would type slower than the
      # same hand told to keep time, which is not what asking for a wobble
      # asks for.
      def wobble
        spread = @style.variation
        factor = Math.exp(@rng.gaussian * spread - (spread**2) / 2.0)
        factor.clamp(0.4, 2.8)
      end

      # Events into `send-keys` lines. Consecutive pauses merge, a pause long
      # enough to read as a break becomes a `wait` of its own, and a line
      # carries at most `keys_per_command` presses so a script stays readable
      # next to the `wait` and `screenshot` lines around it.
      def emit(events)
        args = []
        keys = 0
        pending = 0.0
        flush = lambda do
          add_command([send_keys_name, *args]) if keys.positive?
          args = []
          keys = 0
        end
        rest = lambda do
          next if pending.zero?

          if pending >= @style.wait_threshold
            flush.call
            add_command(["wait", Typing.duration(pending)])
          else
            args << Typing.duration(pending)
          end
          pending = 0.0
        end
        events.each do |kind, value|
          if kind == :pause
            pending += value
            @seconds += value
            next
          end
          rest.call
          flush.call if keys >= @style.keys_per_command
          args << value
          keys += 1
        end
        if keys.positive?
          rest.call
          flush.call
        elsif pending.positive?
          add_command(["wait", Typing.duration(pending)])
        end
        self
      end

      def add_command(args)
        @commands << args.map(&:to_s)
      end
    end

    # A duration in the syntax the socket reads. Milliseconds throughout,
    # because a key line needs the unit and one unit is one fewer thing to
    # be wrong about.
    def self.duration(seconds)
      "#{[(seconds * 1000).round, 0].max}ms"
    end
  end
end

if __FILE__ == $PROGRAM_NAME
  options = { seed: 0 }
  text = []
  args = ARGV.dup
  until args.empty?
    case (word = args.shift)
    when "--seed" then options[:seed] = args.shift
    when "--wpm" then options[:wpm] = args.shift.to_f
    when "--errors" then options[:error_rate] = args.shift.to_f
    when "--hesitation" then options[:hesitation_rate] = args.shift.to_f
    when "--variation" then options[:variation] = args.shift.to_f
    when "--overlay" then options[:overlay] = true
    when "--help", "-h"
      puts "usage: typing.rb [--seed S] [--wpm N] [--errors R] [--hesitation R] " \
           "[--variation R] [--overlay] <text>..."
      exit 0
    else text << word
    end
  end
  abort "typing.rb takes the text to type" if text.empty?

  seed = options.delete(:seed)
  seed = seed.to_s.match?(/\A-?\d+\z/) ? seed.to_i : seed
  typist = Demo::Typing::Typist.new(seed: seed, **options)
  typist.type(text.join(" "))
  print typist.to_script
  warn format("%.1fs of typing in %d commands", typist.seconds, typist.commands.length)
end
