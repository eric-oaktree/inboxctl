#!/usr/bin/env ruby
# frozen_string_literal: true

# The machinery a recorded demo needs, minus the demo.
#
# A scenario file is its scenes and one call:
#
#     require_relative "demo/utils"
#
#     SCENES = [
#       ["Open the inbox", <<~KEYS],
#         send_keys_overlay g
#         wait 350ms
#         type_natural "INBOX"
#         send_keys_overlay enter
#         wait 900ms
#       KEYS
#     ]
#
#     Demo.record(name: "demo-inbox", scenes: SCENES)
#
# Everything else is here: taking a snapshot to run against, launching the
# window on it, playing the scenes, recording the take, writing a still and
# a timeline of what happened when, and closing the window afterwards. See
# dev/remote-control.md for the commands a scene line may use.
#
# A scene's script is text, one command per line, so it can be written by
# hand as above or generated. `Demo::Typing` (dev/demo/typing.rb) is
# required from here and writes exactly this shape, with a hand's timing and
# its typos:
#
#     typist = Demo::Typing::Typist.new(seed: 1979, wpm: 68)
#     typist.command("send-keys-overlay", "g")
#     typist.wait(0.35)
#     typist.type("INBOX")
#     Demo::Scene.new("Open the inbox", typist.to_script)
#
# `Demo::Scene.taken_from` splits one typist's run into titled scenes, so a
# whole take keeps a single stream of keystrokes.
#
# A scene that has to read the window back as it goes, walking to a line of
# a file or waiting for a folder to appear, is written as a block instead,
# with `Demo::Scene.live`, and is handed the session:
#
#     Demo::Scene.live("Add a rule") do |session|
#       Demo::Editing.open(session, :rules, typist: TYPIST).append_line("...")
#     end
#
# Every take runs against a snapshot (dev/demo/snapshot.rb): the source
# configuration home and its store are copied to a directory of this take's
# own, along with the socket the window listens on. Two takes recorded at
# once share nothing, and the source store is never written.
#
# Environment:
#
#   DEMO_SOURCE=~/demo      where the configuration and mail.db are copied from
#   DEMO_ROOT=/tmp/...      where snapshots are kept, one directory per take;
#                           the account's own directory under /tmp by default
#   DEMO_RUN=<dir>          this take's snapshot, in place of DEMO_ROOT/<name>
#   DEMO_SOCK=<path>        the control socket, in place of the snapshot's own
#   UNIQUE=1                name the snapshot after the process too, for two
#                           takes of the same scenario at once
#   OUT=<name>.mp4          the recording; .gif works too
#   FPS=30                  frames per second
#   GEOMETRY=1440x900+240+120   the window the take is recorded at, or `keep`
#   KEEP=1                  reuse the snapshot from the last take
#   KEEP_WINDOW=1           leave the window up after the take, to poke at it
#   ACTIVATE=1              let the window come to the front and take the
#                           keyboard, which a take does not need
#   OVERLAY=1               draw every press, including those a scene left plain
#   DRY_RUN=1               print the scenes and stop
#   STAGE_ONLY=1            take the snapshot and stop, to launch by hand
#   DEMO_SERVER / DEMO_CLI  the binaries to use, for a build made elsewhere

require "fileutils"
require "json"
require "open3"
require "shellwords"

require_relative "snapshot"
# A scenario that writes its own keystrokes gets the typist from the same
# require, since almost every take wants one, and the editor library with
# it, since a scene that writes a rule needs both.
require_relative "typing"
require_relative "editing"

module Demo
  REPO = File.expand_path("../..", __dir__)

  # How long the window is given to close on its own before it is killed.
  QUIT_GRACE = 10

  # A command the window refused, or a run that cannot start.
  class Refused < StandardError; end

  # One titled step of a take: either a script of commands, or a block run
  # against the live session.
  Scene = Struct.new(:title, :script, :action) do
    # The commands a scripted scene runs, as argument arrays. One command
    # per line, with blank lines and `#` comments allowed.
    def commands
      return [] if script.nil?

      script
        .each_line
        .map(&:strip)
        .reject { _1.empty? || _1.start_with?("#") }
        .map { Shellwords.split(_1) }
    end

    def live? = !action.nil?

    # A scene made of whatever `typist` writes in the block.
    #
    # The typist is not reset, so one of them can write a whole take and
    # still be cut into titled scenes: its rhythm carries across them the
    # way a hand's does, instead of restarting at every heading.
    def self.taken_from(typist, title)
      before = typist.commands.length
      yield typist
      written = typist.commands[before..] || []
      new(title, written.map { Shellwords.join(_1) }.join("\n") + "\n", nil)
    end

    # A scene that runs against the window as it goes, for the steps whose
    # next press depends on what the last one did.
    def self.live(title, &block)
      new(title, nil, block)
    end
  end

  # What the environment asked for. One take, one of these.
  class Settings
    attr_reader :name, :out, :fps, :geometry, :server, :cli, :snapshot,
                :keep, :keep_window, :dry_run, :stage_only, :overlay,
                :activate

    def initialize(name:)
      @name = name
      @out  = File.expand_path(ENV.fetch("OUT", "#{name}.mp4"))
      @fps  = Integer(ENV.fetch("FPS", "30"))
      @geometry = ENV.fetch("GEOMETRY", "1440x900+240+120")
      @server = File.expand_path(ENV.fetch("DEMO_SERVER", File.join(REPO, "target/demo/inboxctl")))
      @cli    = File.expand_path(ENV.fetch("DEMO_CLI", File.join(REPO, "target/demo/inboxctl-cli")))
      @keep        = ENV.key?("KEEP")
      @keep_window = ENV.key?("KEEP_WINDOW")
      @dry_run     = ENV.key?("DRY_RUN")
      @stage_only  = ENV.key?("STAGE_ONLY")
      # A take drives the window over the socket, so it never needs the
      # keyboard, and a window that comes to the front takes the desktop
      # away from whoever started the run. ACTIVATE asks for the old
      # behaviour, for watching a take as it is played.
      @activate    = ENV.key?("ACTIVATE")
      # Whether a press that names no overlay of its own is drawn. Off, so
      # only what a scene asked to show is shown.
      @overlay     = ENV.key?("OVERLAY")
      @sock        = ENV["DEMO_SOCK"]
      @snapshot    = Snapshot.new(ENV.fetch("DEMO_RUN") { default_run_dir(name) })
    end

    # The snapshot carries its own socket, so two takes at once never share
    # one; `DEMO_SOCK` overrides it for a window started by hand.
    def record_to(path)
      @out = File.expand_path(path)
    end

    def sock = @sock || snapshot.sock

    # The still written beside the recording: the same name, as a PNG.
    def still = "#{out.sub(/\.[^.]+\z/, "")}.png"

    # The timeline written beside it: the same name again, as text.
    def timeline = "#{out.sub(/\.[^.]+\z/, "")}.txt"

    private

    def default_run_dir(name)
      directory = ENV.key?("UNIQUE") ? "#{name}-#{Process.pid}" : name
      File.join(Snapshot::ROOT, directory)
    end
  end

  # What a scene spent against what its script asked for.
  #
  # Every duration a command carries is time the take meant to take: a
  # rest between two presses, a beat held before a screenshot. What is
  # left is what the socket and the window cost, and a recording shows
  # none of it. A press that costs more than a frame is the difference
  # between a take that plays at the speed it was written for and one
  # that crawls, so every take says.
  class Tally
    attr_reader :wall, :asked, :presses

    def initialize = reset

    def reset
      @wall = 0.0
      @asked = 0.0
      @presses = 0
      self
    end

    # One command: how long it took, and what it carried.
    def took(seconds, args)
      @wall += seconds
      name = args.first.to_s
      args.drop(1).each do |word|
        if (rest = Demo.seconds_in(word))
          @asked += rest
        elsif name.start_with?("send-keys")
          @presses += 1
        elsif name.start_with?("type")
          @presses += word.to_s.length
        end
      end
      self
    end

    # What a press cost beyond the rest the script wrote after it.
    def over_the_script
      @presses.positive? ? (@wall - @asked) / @presses : 0.0
    end

    def to_s
      format(
        "%.1fs, %.1fs of it asked for; %d press(es) at %.0fms over the script",
        wall, asked, presses, over_the_script * 1000
      )
    end
  end

  # When the take did what, in milliseconds from the first frame.
  #
  # A recording carries frames and nothing else, so nothing in it says
  # which millisecond a key went down or which one the window changed
  # colour on. A timeline says both, as a text file beside the recording,
  # for anyone scoring the take: music written against these numbers matches
  # the picture.
  #
  # A key line carries its own rests, so the first press on it takes the
  # moment the line was sent and every later one takes the rests written
  # ahead of it. What the socket and the window cost is paid by the next
  # command, whose moment is measured afresh, so nothing accumulates over
  # a take.
  class Timeline
    KEY_COMMANDS = %w[send-keys send-keys-overlay send-keys-quiet].freeze
    TYPE_COMMANDS = %w[type type-natural type-natural-overlay].freeze

    # How the columns are written: the millisecond, what happened, and
    # what it happened to.
    ROW = "%7d  %-5s  %s"

    Event = Struct.new(:ms, :kind, :detail)

    attr_reader :events

    def initialize
      @events = []
      @t0 = nil
    end

    def started? = !@t0.nil?

    # Frame zero. Every millisecond a timeline reports is counted from the
    # moment the encoder was told to run.
    def start(at = Timeline.now)
      @t0 = at
      @events.clear
      add(0, "start")
      self
    end

    def offset(at = Timeline.now) = (((at - @t0) * 1000).round if started?)

    # One command the window was given, and the moment it was given it.
    def command(args, at)
      return self unless started?

      name = args.first.to_s
      ms = offset(at)
      if KEY_COMMANDS.include?(name)
        args.drop(1).each do |word|
          if (rest = Demo.seconds_in(word))
            ms += (rest * 1000).round
          else
            add(ms, "key", word)
          end
        end
      elsif TYPE_COMMANDS.include?(name)
        add(ms, "type", args[1])
      end
      self
    end

    # Something the commands cannot say for themselves: the theme the
    # window went to, the scene that began.
    #
    # `timed_by: :last_key` dates the mark by the press that caused it, which
    # is what a change made on a key wants: proving the change arrived takes
    # time of its own, and none of that time is on screen.
    def mark(kind, detail = nil, timed_by: :now, at: Timeline.now)
      return self unless started?

      ms = (timed_by == :last_key ? last_key_ms : nil) || offset(at)
      add(ms, kind, detail)
    end

    # The file, as text. Events are given in time order, and two at the
    # same millisecond keep the order they were written in.
    def to_s(header: [])
      lines = header.map { "# #{_1}" }
      lines += [
        "#",
        "# time is milliseconds from the first recorded frame",
        "# <ms>  <event>  <detail>",
        "",
      ]
      in_order.each { lines << format(ROW, _1.ms, _1.kind, _1.detail).rstrip }
      lines.join("\n") + "\n"
    end

    def write(path, header: [])
      File.write(path, to_s(header: header))
      path
    end

    def self.now = Process.clock_gettime(Process::CLOCK_MONOTONIC)

    private

    def in_order = @events.each_with_index.sort_by { |event, index| [event.ms, index] }.map(&:first)

    def last_key_ms = @events.reverse.find { _1.kind == "key" }&.ms

    def add(ms, kind, detail = nil)
      @events << Event.new(ms, kind, detail.to_s)
      self
    end
  end

  # One window, driven over its control socket.
  class Session
    attr_reader :settings, :pid, :tally, :timeline

    def initialize(settings)
      @settings = settings
      @pid = nil
      @recording = false
      @tally = Tally.new
      @timeline = Timeline.new
    end

    def snapshot = settings.snapshot

    # One command on the socket, returning its printed answer.
    #
    # A refused command stops the take unless the caller says otherwise: a
    # scene that did not happen is worse in a recording than no recording.
    def control(*args, allow_failure: false)
      words = args.map(&:to_s)
      started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      out, err, status = Open3.capture3(settings.cli, "--sock", settings.sock, *words)
      @tally.took(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started, words)
      @timeline.command(words, started)
      return out.strip if status.success? || allow_failure

      raise Refused, "#{args.join(" ")}: #{err.strip.empty? ? out.strip : err.strip}"
    end

    def status = JSON.parse(control("status"))

    # Presses keys, marked on screen unless told otherwise.
    #
    # Both spellings answer for themselves: `overlay: false` is the quiet
    # one, so a press stays undrawn even under a scene that turned the
    # standing overlay on.
    def press(*keys, overlay: true)
      control(overlay ? "send-keys-overlay" : "send-keys-quiet", *keys.flatten)
    end

    def wait(seconds) = control("wait", Typing.duration(seconds))

    # Waits for something the window is about to become true about, asking
    # every `interval` until `timeout` runs out. Returns what the block
    # last answered.
    def wait_until(what, timeout: 10.0, interval: 0.15)
      deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + timeout
      loop do
        answer = yield status
        return answer if answer

        raise Refused, "#{what} did not happen within #{timeout}s" if
          Process.clock_gettime(Process::CLOCK_MONOTONIC) > deadline

        sleep interval
      end
    end

    def start
      check_binaries
      stage
      return if settings.stage_only

      puts "starting #{settings.server} on #{settings.sock}"
      @pid = spawn(
        settings.server, *launch_args,
        out: snapshot.log, err: [:child, :out]
      )
      puts "  pid #{@pid}, log #{snapshot.log}"

      control("wait-for-start", "60s")
      opening = status
      unless opening["demo"]
        raise Refused, "#{settings.server} was not built with --cfg demo; run `task demo:build`"
      end

      puts "  up: #{opening.dig("frame", "width")}x#{opening.dig("frame", "height")} " \
           "at scale #{opening["scale"]}, showing #{opening.dig("view", "title")}"
      opening
    end

    # The command line this take's window is opened on, with the socket the
    # settings chose.
    def launch_args
      args = ["--sock", settings.sock, "--config-home", snapshot.dir, "--db", snapshot.db]
      args << "--no-activate" unless settings.activate
      args
    end

    def start_recording
      # The standing overlay is left alone unless OVERLAY says otherwise.
      # A scene marks the presses worth marking by asking for the drawn
      # spelling; turning it on for the whole take would draw every press
      # a scene never asked to show, letter by letter.
      control("overlay", settings.overlay ? "on" : "off")
      # A moment on the opening frame, so the take does not start mid-motion.
      control("wait", "700ms")
      control("video", "start", settings.out, "fps", settings.fps.to_s)
      @timeline_written = false
      @timeline.start
      @recording = true
      puts "recording #{settings.out} at #{settings.fps} fps"
    end

    # Runs the scenes in order, reporting what the window shows after each.
    def play(scenes)
      scenes.each_with_index do |scene, index|
        puts "#{index + 1}/#{scenes.length} #{scene.title}"
        tally.reset
        timeline.mark("scene", scene.title)
        if scene.live?
          scene.action.call(self)
        else
          scene.commands.each do |command|
            puts "   -> #{command.join(" ")}"
            control(*command)
          end
        end
        spent = tally.to_s
        view = status["view"]
        puts "      #{view["title"]}: #{view["rows"]} row(s), #{view["marked"]} marked"
        puts "      #{spent}"
      end
    end

    # The folders the store holds, as `{path => count}`.
    #
    # Read with `inboxctl-cli --db`, beside the window and not through it:
    # what a rules pass produced is a fact about the store, and the window
    # has no command that lists it. SQLite's write-ahead log lets
    # the two read the file at once.
    def folders
      out, err, status = Open3.capture3(settings.cli, "--db", snapshot.db, "folders")
      unless status.success?
        # A pass writing the store can hold it for a moment, so this is
        # worth retrying; it is never worth swallowing.
        warn "  ? listing folders failed: #{err.strip}"
        return {}
      end

      out.each_line.filter_map { |line|
        next unless (match = line.chomp.match(/\A\s*(\d+)\s\s+(\S.*)\z/))

        [match[2], Integer(match[1])]
      }.to_h
    end

    # Writes a mark into the timeline. See `Timeline#mark`.
    def mark(kind, detail = nil, timed_by: :now)
      timeline.mark(kind, detail, timed_by: timed_by)
      self
    end

    def screenshot(path = settings.still)
      control("screenshot", path)
      puts "still: #{path}"
    end

    # Closes the recording and says what it produced.
    def stop_recording
      return unless @recording

      summary = JSON.parse(control("video", "stop"))
      @recording = false
      write_timeline
      puts "recorded #{summary["frames"]} frames over #{summary["seconds"]}s " \
           "(#{summary["width"]}x#{summary["height"]}, #{summary["encoded_by"] || "PNG frames"})"
      puts "  #{summary["path"]}"
      summary
    end

    # Everything a take owes whether or not it finished: the encoder is
    # closed and the window goes, so a run that fell over leaves neither.
    def finish
      control("video", "stop", allow_failure: true) if @recording
      @recording = false
      write_timeline
      return unless @pid

      if settings.keep_window
        puts "the window is still up as pid #{@pid}; KEEP_WINDOW asked for that"
      else
        quit
      end
    end

    # SIGTERM is the way out: the store is closed and the geometry saved on
    # the way. Cmd-Q would be the other one, but the Quit item belongs to
    # AppKit's menu bar and a press synthesized into the window never
    # reaches it.
    def quit
      print "closing the window (pid #{@pid}) ... "
      Process.kill("TERM", @pid)
      deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + QUIT_GRACE
      until Process.waitpid(@pid, Process::WNOHANG)
        if Process.clock_gettime(Process::CLOCK_MONOTONIC) > deadline
          Process.kill("KILL", @pid)
          Process.waitpid(@pid)
          return puts "did not close in #{QUIT_GRACE}s; killed"
        end
        sleep 0.1
      end
      puts "closed"
    rescue Errno::ESRCH, Errno::ECHILD
      puts "already gone"
    ensure
      @pid = nil
    end

    private

    # The timeline, once per take: the first call writes it and the second
    # finds it written, so a take that fell over between the two keeps
    # what it had played.
    def write_timeline
      return unless timeline.started? && !@timeline_written

      timeline.mark("end")
      @timeline_written = true
      timeline.write(settings.timeline, header: [
        "#{settings.name}: what happened when, for #{File.basename(settings.out)}",
        "recorded at #{settings.fps} fps",
      ])
      puts "timeline: #{settings.timeline}"
    end

    def check_binaries
      [settings.server, settings.cli].each do |binary|
        next if File.executable?(binary)

        raise Refused, "#{binary} is missing; run `task demo:build` first"
      end
    end

    def stage
      snapshot.stage(keep: settings.keep)
      snapshot.write_geometry(settings.geometry)
    rescue Snapshot::Error => error
      raise Refused, error.message
    end
  end

  module_function

  # The seconds a command word asks for, or nil when the word is a key and
  # not a rest.
  def seconds_in(word)
    match = /\A(\d+(?:\.\d+)?)(ms|s)\z/.match(word.to_s)
    return nil unless match

    match[2] == "s" ? match[1].to_f : match[1].to_f / 1000.0
  end

  # Reads a scene list written as `[title, script]` pairs, or already as
  # [`Scene`]s.
  def scenes(list)
    list.map { _1.is_a?(Scene) ? _1 : Scene.new(_1[0], _1[1], nil) }
  end

  # Records one take: snapshot, launch, play, still, stop, close.
  #
  # `name` names the snapshot directory and, when `OUT` says nothing, the
  # recording.
  def record(name:, scenes:)
    settings = Settings.new(name: name)
    scenes = Demo.scenes(scenes)

    if settings.dry_run
      puts "would record #{settings.out} at #{settings.fps} fps, #{scenes.length} scenes:"
      scenes.each_with_index do |scene, index|
        puts "  #{index + 1}. #{scene.title}"
        if scene.live?
          puts "       (written against the window as it runs)"
        else
          scene.commands.each { puts "       #{_1.join(" ")}" }
        end
      end
      return
    end

    session = Session.new(settings)
    begin
      session.start
      if settings.stage_only
        puts
        puts "staged; launch it yourself with"
        puts "  #{settings.server} #{session.launch_args.join(" ")}"
        return
      end

      session.start_recording
      session.play(scenes)
      session.control("wait", "800ms")
      session.screenshot
      session.stop_recording
    ensure
      session.finish
    end

    puts "the take ran against #{settings.snapshot.db}, " \
         "so #{settings.snapshot.source_db} is as it was"
  rescue Refused, Editing::Error => error
    warn "  ! #{error.message}"
    exit 1
  end
end
