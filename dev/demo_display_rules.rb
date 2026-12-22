#!/usr/bin/env ruby
# frozen_string_literal: true

# Five seconds: original GitHub subjects for 1.5s, display rules for 3.5s.
# Captures both states from the app, then assembles them with ImageMagick.
# Preparation and editing happen between captures, outside the GIF.
#
# Run as Proxima's active desktop user, with demo-enabled inboxctl and inboxctl-cli:
# Install the source configuration's UI font there before capturing; the
# application otherwise uses a fallback. The default is JetBrains Mono.
#   ruby dev/demo_display_rules.rb
#   DEMO_SOURCE=/path/to/generated/demo OUT=/tmp/display.gif ruby dev/demo_display_rules.rb
#   DRY_RUN=1 ruby dev/demo_display_rules.rb
#
# Uses the snapshot harness's DEMO_SOURCE, DEMO_SERVER, DEMO_CLI, DEMO_RUN,
# GEOMETRY, KEEP and KEEP_WINDOW settings. OUT must end in .gif. MAGICK can
# name an ImageMagick executable outside PATH. The output defaults to
# target/demo-display-rules.gif, with -before.png and -after.png beside it.

require "socket"
require_relative "demo/utils"

module Demo
  module DisplayClip
    SENDER = "notifications@not-github.com"
    QUERY = "from:#{SENDER}"
    HOLDS = [150, 350].freeze # GIF delays are hundredths of a second.

    RULES = <<~'RULES'
      from:notifications@not-github.com -> match:msg /^Re: / replace ""
      from:notifications@not-github.com -> match:msg /\[[^\]]+\/([^\]]+)\]/ replace "$1" color cyan
      from:notifications@not-github.com -> match:msg /\(PR #(\d+)\)$/ replace "#$1" color cyan
      from:notifications@not-github.com -> ralign:msg /\S/ /#\d+$/
      from:notifications@not-github.com -> match:msg /Run succeeded:/ replace "PASS" color green
      from:notifications@not-github.com -> match:msg /Run failed:/ replace "FAIL" color red
    RULES

    # Keep the sidebar and reading pane visible around the changing list.
    # Font settings and message rules come from the source configuration.
    class Session < Demo::Session
      private

      def stage
        super
        path = snapshot.config_file("inboxctl", "config.toml")
        text = File.read(path)
        { "general" => { "editor" => '""' },
          "ui" => { "layout" => '"( folders / tags ) | ( message_list / message )"',
                    "clock_format" => '""' } }.each do |table, settings|
          settings.each { |key, value| text = DisplayClip.setting(text, table, key, value) }
        end
        File.write(path, text)
        File.write(snapshot.config_file("inboxctl", "display-rules"), "")
        File.write(snapshot.config_file("inboxctl", "layout.toml"), <<~TOML)
          from_column = 0.16
          [splits]
          "/" = [0.20]
          "/0" = [0.72]
          "/1" = [0.42]
        TOML
      end
    end

    module_function

    # Update one scalar in its own TOML table, preserving the source theme
    # and account definitions. Values here are fixed TOML literals.
    def setting(text, table, key, value)
      section = /^\[#{Regexp.escape(table)}\][^\n]*\n.*?(?=^\[|\z)/m
      assignment = /^#{Regexp.escape(key)}\s*=.*$/
      line = "#{key} = #{value}"
      unless text.match?(section)
        return "#{text}\n[#{table}]\n#{line}\n"
      end

      text.sub(section) do |body|
        body.match?(assignment) ? body.sub(assignment, line) : "#{body.rstrip}\n#{line}\n"
      end
    end

    def command(*args)
      out, err, status = Open3.capture3(*args)
      raise Demo::Refused, "#{args.first}: #{err.strip}" unless status.success?

      out
    rescue Errno::ENOENT
      raise Demo::Refused, "#{args.first} is missing; install it or set its executable path"
    end

    def check_mail(snapshot)
      json = command("sqlite3", "-readonly", "-json", snapshot.db, <<~SQL)
        SELECT id, subject FROM messages
        WHERE from_addr = '#{SENDER}' ORDER BY date DESC, id DESC LIMIT 8;
      SQL
      rows = json.strip.empty? ? [] : JSON.parse(json)
      subjects = rows.map { _1.fetch("subject") }
      suitable = rows.length == 8 && subjects.any? { _1.include?("Run succeeded:") } &&
                 subjects.any? { _1.include?("Run failed:") } &&
                 subjects.any? { _1.match?(/\(PR #\d+\)$/) }
      return puts "mail: eight recent GitHub messages include PRs, successful runs and failed runs" if suitable

      raise Demo::Refused,
            "DEMO_SOURCE needs eight recent #{SENDER} messages including a PR, " \
            "a successful run and a failed run; use the generator's scenarios/demo.toml bundle"
    end

    def view_identity(status)
      [status.fetch("frame"), status.fetch("view"), status.fetch("selected")]
    end

    def capture(session, before, after)
      session.control("overlay", "off")
      session.press("/", overlay: false)
      session.control("type", QUERY)
      session.press("enter", overlay: false)
      session.wait_until("GitHub search results", timeout: 30) do |status|
        !status.dig("open", "searching") && status.dig("view", "title") == QUERY &&
          status.dig("view", "rows").to_i >= 8
      end
      session.press("o", "t", overlay: false) if session.status.dig("view", "threaded")
      session.wait(1)
      session.press("shift-k", overlay: false)
      session.wait(0.3)
      first = session.status.dig("selected", "id")
      session.press("j", overlay: false)
      session.wait_until("the second message being selected") do |status|
        status.dig("selected", "id") && status.dig("selected", "id") != first
      end
      session.control("move", "0", "0")
      session.wait(1)
      original = view_identity(session.status)
      puts "capture: original subjects"
      session.screenshot(before)

      puts "rules: apply subject rewrites, PR alignment and run colors"
      editor = Demo::Editing.open(session, :display_rules, overlay: false)
      RULES.each_line { editor.append_line(_1.chomp) }
      editor.save.close
      session.wait(1)
      unless view_identity(session.status) == original
        raise Demo::Refused, "the view, selection or geometry changed while applying display rules"
      end
      puts "capture: transformed subjects"
      session.screenshot(after)
    end

    def assemble(magick, before, after, out)
      dimensions = [before, after].map { command(magick, "identify", "-format", "%wx%h", _1) }
      raise Demo::Refused, "capture dimensions differ" unless dimensions.uniq.length == 1
      signatures = [before, after].map { command(magick, "identify", "-format", "%#", _1) }
      raise Demo::Refused, "display rules did not change the captured image" if signatures.uniq.length == 1

      puts "gif: assemble #{dimensions.first}, 1.5s before, 3.5s after, repeating"
      command(magick, "-delay", HOLDS[0].to_s, before,
              "-delay", HOLDS[1].to_s, after, "-loop", "0", out)
      delays = command(magick, "identify", "-format", "%T\n", out).lines.map(&:to_i)
      raise Demo::Refused, "GIF frame delays are #{delays.inspect}, expected #{HOLDS.inspect}" unless delays == HOLDS

      puts "wrote #{out} (#{File.size(out)} bytes, 5 seconds)"
    end

    def run
      ENV["OUT"] ||= File.join(Demo::REPO, "target", "demo-display-rules.gif")
      ENV["GEOMETRY"] ||= "1440x820+0+0"
      settings = Demo::Settings.new(name: "demo-display-rules")
      raise Demo::Refused, "OUT must end in .gif" unless File.extname(settings.out).downcase == ".gif"

      if settings.dry_run
        puts "Would snapshot #{settings.snapshot.source}, then show GitHub mail in the full workspace on Proxima."
        puts "Uses the source font settings; install its configured font on Proxima before capture."
        puts "Would capture original subjects, apply these rules off camera, then capture the same view:"
        puts RULES
        puts "Would write #{settings.out}: original for 1.5s, transformed for 3.5s, repeating."
        return
      end

      unless Socket.gethostname.split(".").first.casecmp?("proxima")
        raise Demo::Refused, "Run this demo on Proxima. DRY_RUN=1 can be used locally."
      end
      if RUBY_PLATFORM.include?("darwin") && File.stat("/dev/console").uid != Process.uid
        raise Demo::Refused, "Run as Proxima's active desktop user; this SSH account cannot open the demo window."
      end
      magick = ENV.fetch("MAGICK", "magick")
      command(magick, "-version")
      FileUtils.mkdir_p(File.dirname(settings.out))
      base = settings.out.sub(/\.gif\z/i, "")
      session = Session.new(settings)
      begin
        session.start
        return if settings.stage_only

        check_mail(session.snapshot)
        before, after = ["#{base}-before.png", "#{base}-after.png"]
        capture(session, before, after)
        assemble(magick, before, after, settings.out)
      ensure
        session.finish
      end
    rescue Demo::Refused, Demo::Editing::Error => error
      warn "display demo: #{error.message}"
      exit 1
    end
  end
end

Demo::DisplayClip.run if $PROGRAM_NAME == __FILE__
