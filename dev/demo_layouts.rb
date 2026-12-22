#!/usr/bin/env ruby
# frozen_string_literal: true

# Records a demo of the window being rearranged: the settings file is
# opened with `c c`, the `layout` line is written again, and the panes take
# their new places as the file is saved. Each arrangement is then read mail
# in, so the take shows what each shape is like to use as well as what it
# looks like.
#
# `task demo:layouts` builds the demo binaries and runs this. The harness
# is dev/demo/utils.rb, the editor is driven through dev/demo/editing.rb,
# and dev/remote-control.md describes both.
#
# The keys are the application's own: `c c` opens the settings, `j`/`k`
# walk the list, `Alt-J` scrolls the open message, and `g` goes to a
# folder. See docs/basics.md, and docs/configuration.md for what a layout
# expression may say.

require_relative "demo/utils"

# One hand types the whole take, quickly and without typos. The writing is
# how the window is rearranged; the arrangement is what the take is about.
TYPIST = Demo::Typing::Typist.new(
  seed: 8123,
  wpm: 275,
  variation: 0.24,
  error_rate: 0.4,
  hesitation_rate: 0.3,
  overlay: false,
)

# The arrangements the take walks through, in order. `|` puts panes in
# columns, `/` in rows, and a pane left out is not drawn. The last one is
# what the window opens with, so the take ends on the arrangement it began
# on.
LAYOUTS = [
  "( folders / tags ) | message_list | message",
  "message_list / ( folders | tags | message )",
  "folders | ( message_list / message )",
  "( folders / tags ) | ( message_list / message )",
].freeze

# The beat held after the layout is written, and again after it is saved:
# long enough to read the line, and to see the panes take their places.
READ_THE_LINE = 1.0

def scene(title, &block)
  Demo::Scene.taken_from(TYPIST, title, &block)
end

# The marked kind of press: a plate at the foot of the window naming what
# was pressed, which is the point of a demo of keyboard work.
def marked(typist, *keys)
  typist.command("send-keys-overlay", *keys)
end

# Reading down the list with the new arrangement on screen: three messages
# opened, one of them scrolled.
def read_some_mail(session)
  session.press("j")
  session.wait(0.7)
  session.press("j")
  session.wait(0.7)
  session.press("alt-j", Demo::Typing.duration(0.2), "alt-j")
  session.wait(0.6)
  session.press("k")
  session.wait(0.9)
end

LAYOUT_SCENES = LAYOUTS.map do |layout|
  # Written against the live window: where the cursor arrives in the settings
  # file depends on how the file wraps in the pane it is drawn in, and that
  # pane is a different one under every arrangement here.
  Demo::Scene.live("Lay the panes out as #{layout}") do |session|
    settings = Demo::Editing.open(session, :settings, typist: TYPIST)
    session.wait(0.4)
    settings.set("layout", layout, table: "ui")
    # The line is on screen to be read before it is saved, and the panes
    # have taken their places before the editor goes.
    session.wait(READ_THE_LINE)
    settings.save
    session.wait(READ_THE_LINE)
    settings.close
    session.wait(0.6)
    read_some_mail(session)
  end
end

SCENES = [
  scene("Open the inbox") do |t|
    marked(t, "g")
    t.wait(0.3)
    t.type("INBOX")
    t.wait(0.3)
    marked(t, "enter")
    t.wait(0.8)
  end,
  *LAYOUT_SCENES,
].freeze

Demo.record(name: "demo-layouts", scenes: SCENES)
