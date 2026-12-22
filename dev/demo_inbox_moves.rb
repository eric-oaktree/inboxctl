#!/usr/bin/env ruby
# frozen_string_literal: true

# Records a demo of filing mail: walk the inbox, mark three messages, move
# them to Transactional, colour a flag, archive one and take it back.
#
# `task demo:inbox` builds the demo binaries and runs this. Everything but
# the scenes below lives in dev/demo/utils.rb, whose header lists the
# switches; dev/remote-control.md describes the commands a scene may use.
#
# The keys are the application's own: `g` goes to a folder, `j`/`k` walk the
# list, Space marks a row, `m v` moves what is marked, `m f` flags it and a
# digit straight after colours the flag, `m a` archives, and `u` takes the
# last action back. See docs/basics.md.

require_relative "demo/utils"

# One hand types the whole take. The seed is what makes a recording that
# has to be made twice type the same way both times.
#
# The overlay is off on the typist, so a folder name typed into a picker
# does not put a plate on screen per letter; the presses worth marking ask
# for `send-keys-overlay` by name.
TYPIST = Demo::Typing::Typist.new(seed: 1979, wpm: 68, overlay: false)

def scene(title, &block)
  Demo::Scene.taken_from(TYPIST, title, &block)
end

# `press` here is the marked kind: a plate at the foot of the window naming
# what was pressed, which is the whole point of a demo of keyboard work.
def marked(typist, *keys)
  typist.command("send-keys-overlay", *keys)
end

SCENES = [
  scene("Open the inbox") do |t|
    marked(t, "g")
    t.wait(0.35)
    t.type("INBOX")
    t.wait(0.4)
    marked(t, "enter")
    t.wait(0.9)
  end,

  scene("Read down the list") do |t|
    marked(t, "j", "450ms", "j", "450ms", "j")
    t.wait(0.9)
  end,

  scene("Mark three messages") do |t|
    marked(t, "space", "400ms", "j", "250ms", "space", "400ms", "j", "250ms", "space")
    t.wait(0.9)
  end,

  scene("File them under Transactional") do |t|
    marked(t, "m", "200ms", "v")
    t.wait(0.5)
    t.type("Transactional")
    t.wait(0.5)
    marked(t, "enter")
    t.wait(1.5)
  end,

  scene("Flag the next one green") do |t|
    marked(t, "j")
    t.wait(0.4)
    marked(t, "m", "200ms", "f")
    t.wait(0.4)
    marked(t, "3")
    t.wait(0.9)
  end,

  scene("Archive it, then take it back") do |t|
    marked(t, "m", "200ms", "a")
    t.wait(1.2)
    marked(t, "u")
    t.wait(1.2)
  end,
].freeze

Demo.record(name: "demo-inbox", scenes: SCENES)
