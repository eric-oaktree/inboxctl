#!/usr/bin/env ruby
# frozen_string_literal: true

# Records a short demo of the window changing color: the settings file is
# opened with `c c`, and the `theme` line is written again once per theme,
# each save repainting every pane on the spot. The theme the window opened
# on goes back last, so the take ends where it started.
#
# `task demo:themes` builds the demo binaries and runs this. The harness is
# dev/demo/utils.rb, the editor is driven through dev/demo/editing.rb, and
# dev/remote-control.md describes both.
#
# The take writes demo-themes.txt beside the recording: every press and
# every theme the window went to, in milliseconds from the first frame,
# which is what a score is written against.
#
# The names are not written here. The window writes every built-in theme to
# <config home>/inboxctl/themes/<name>.default.toml on startup and a theme
# of your own is written next to it as <name>.toml, so the take reads that
# directory once the window is up and shows whatever the snapshot holds.

require_relative "demo/utils"

# A quick, even hand: the take is about the color arriving, so the beat is
# fast and the typos are off.
TYPIST = Demo::Typing::Typist.new(
  seed: 2711,
  wpm: 190,
  variation: 0.12,
  error_rate: 0.0,
  hesitation_rate: 0.0,
  overlay: false,
)

# How long a theme is left on screen before the next name is typed.
HOLD = 0.9

# The themes a configuration home carries, by name: the built-ins the
# window wrote out and any theme file of your own beside them, each named
# once however many files spell it.
def themes_in(dir)
  Dir.glob(File.join(dir, "*.toml"))
     .map { File.basename(_1).sub(/(\.default)?\.toml\z/, "") }
     .uniq
     .sort
end

# Every theme once, with the one the window opened on last: a take that
# ends on the theme it started on can be looped.
def order(themes, opened)
  themes.include?(opened) ? (themes - [opened]) + [opened] : themes
end

SCENES = [
  Demo::Scene.live("Show every theme the snapshot carries") do |session|
    themes = themes_in(session.snapshot.config_file("inboxctl", "themes"))
    raise Demo::Refused, "no theme files under #{session.snapshot.dir}" if themes.empty?

    # What the window is drawing in, which it answers for itself: a
    # configuration file that names no theme is one the window is drawing
    # in its own default, and the file cannot say which that is.
    opened = session.status["theme"]
    settings = Demo::Editing.open(session, :settings, typist: TYPIST)
    puts "      themes: #{themes.join(", ")} (opened on #{opened})"
    session.wait(0.6)

    order(themes, opened).each do |name|
      settings.set("theme", name, table: "ui").save
      # Every pane repaints on Cmd-S, so the theme takes the moment of
      # that press; the check that the save was taken costs time of its own.
      session.mark("theme", name, timed_by: :last_key)
      puts "      theme: #{name}"
      session.wait(HOLD)
    end

    settings.close
    session.wait(0.5)
  end,
].freeze

Demo.record(name: "demo-themes", scenes: SCENES)
