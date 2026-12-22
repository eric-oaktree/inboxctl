#!/usr/bin/env ruby
# frozen_string_literal: true

# Records a demo of writing a rule: look at the mail from Alex, open the
# rules file with `c r`, add a line filing it under VIP/Alex, save with
# Cmd-S, close the editor with Escape, wait for the pass to place the mail,
# and go to the folder the rule made.
#
# `task demo:rule` builds the demo binaries and runs this. The harness is
# dev/demo/utils.rb, the editor is driven through dev/demo/editing.rb, and
# dev/remote-control.md describes both.

require_relative "demo/utils"

# One hand types the whole take, in the editor and in the modals alike. The
# seed is what makes a recording that has to be made twice type the same
# way both times.
TYPIST = Demo::Typing::Typist.new(seed: 4711, wpm: 86, overlay: false)

# The rule being written, and the folder its `file` action makes.
RULE = "from:Alex -> file VIP/Alex"
FOLDER = "VIP/Alex"

def scene(title, &block)
  Demo::Scene.taken_from(TYPIST, title, &block)
end

# The marked kind of press: a plate at the foot of the window naming what
# was pressed, which is the point of a demo of keyboard work.
def marked(typist, *keys)
  typist.command("send-keys-overlay", *keys)
end

SCENES = [
  scene("Find the mail from Alex") do |t|
    marked(t, "/")
    t.wait(0.4)
    t.type("from:Alex")
    t.wait(0.3)
    marked(t, "enter")
    t.wait(1.4)
  end,

  # The editor is walked and typed into against the live window: where the
  # cursor arrives depends on how the file wraps in the pane, which only the
  # window knows.
  Demo::Scene.live("Write a rule for it") do |session|
    rules = Demo::Editing.open(session, :rules, typist: TYPIST)
    puts "      rules: #{rules.line_count} line(s) in #{rules.path}"
    session.wait(0.7)

    rules.append_line(RULE)
    session.wait(0.7)
    rules.save
    puts "      saved: #{rules.line_count} line(s), last is #{rules.lines.reject(&:empty?).last.inspect}"

    session.wait(0.5)
    rules.close
  end,

  Demo::Scene.live("Wait for the pass to file it") do |session|
    # The rules run over the whole store behind the editor. How long that
    # takes is the store's business, so the take waits for the folder to
    # exist instead of guessing at a number.
    count = session.wait_until("#{FOLDER} to be filled", timeout: 120) do
      session.folders[FOLDER]
    end
    puts "      #{FOLDER} holds #{count} message(s)"
    session.wait(0.6)
  end,

  scene("Go to the folder the rule made") do |t|
    marked(t, "g")
    t.wait(0.4)
    t.type(FOLDER)
    t.wait(0.5)
    marked(t, "enter")
    t.wait(1.6)
  end,
].freeze

Demo.record(name: "demo-rule-vip", scenes: SCENES)
