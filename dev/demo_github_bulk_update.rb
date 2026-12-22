#!/usr/bin/env ruby
# frozen_string_literal: true

# Run `ruby dev/demo_github_bulk_update.rb` on Proxima to record this take.
# DEMO_SOURCE must contain unread GitHub notifications, including a few
# "Run failed" messages. The harness copies the store before changing it.

require_relative "demo/utils"

TYPIST = Demo::Typing::Typist.new(
  seed: 20260905,
  wpm: 165,
  variation: 0.13,
  error_rate: 0.0,
  hesitation_rate: 0.0,
  overlay: false,
)

def scene(title, &block)
  Demo::Scene.taken_from(TYPIST, title, &block)
end

def search(typist, query)
  typist.command("send-keys-overlay", "/")
  typist.wait(0.3)
  # Search starts with the current query or folder. Replace that text.
  typist.press("ctrl-e", "ctrl-u")
  typist.type(query)
  typist.wait(0.5)
  typist.command("send-keys-overlay", "enter")
  typist.wait(1.5)
end

SCENES = [
  scene("Find unread GitHub mail excluding failed runs") do |t|
    search(t, "from github is:unread not \"run failed\"")
  end,

  scene("Mark every search result read") do |t|
    t.command("send-keys-overlay", "M", "600ms", "r")
    t.wait(1.5)
  end,

  scene("Show GitHub mail with failed runs still unread") do |t|
    search(t, "from github is:unread")
    t.wait(2.0)
  end,
].freeze

Demo.record(name: "demo-github-bulk-update", scenes: SCENES)
