#!/usr/bin/env ruby
# frozen_string_literal: true

# A worked demo session: starts the demo build on a socket of its own and
# plays a script of commands at it. `task demo:play` builds and runs this.
#
# Everything the session uses lives under /tmp: its own configuration home,
# its own store, its own socket. Nothing here can reach a copy of
# inboxctl someone is reading mail in.

require "shellwords"

SOCK        = ENV.fetch("DEMO_SOCK", "/tmp/inboxctl-demo.sock")
CONFIG_HOME = ENV.fetch("DEMO_CONFIG_HOME", "/tmp/inboxctl-demo")
DB          = ENV.fetch("DEMO_DB", "/tmp/inbox-demo.db")
LOG         = ENV.fetch("DEMO_LOG", "demo.log")

SERVER = "./target/demo/inboxctl"
CLI    = "./target/demo/inboxctl-cli"

# One command per line, in the CLI's own argument syntax. Quoted arguments
# stay one argument: `send_keys_overlay "m" 50ms "n"` is three arguments.
SCRIPT = <<~COMMANDS
  wait-for-start
  overlay on
  video start demo.mp4 fps 30
  send_keys_overlay "m" 50ms "n"
  wait 100ms
  type_natural "you@email.com"
  send_keys escape 50ms tab 50ms tab
  type_natural "Hello, "
  wait 100ms
  send_keys enter
  type_natural "This is example of writing e-mail"
  wait 500ms
  screenshot demo.png
  video stop
COMMANDS

[SERVER, CLI].each do |binary|
  next if File.executable?(binary)

  abort "#{binary} is missing; run `task demo:build` first"
end

puts "starting #{SERVER} on #{SOCK}, log in #{LOG}"
pid = spawn(
  SERVER,
  "--sock", SOCK,
  "--config-home", CONFIG_HOME,
  "--db", DB,
  out: LOG, err: [:child, :out]
)
puts "server pid #{pid}"

SCRIPT.each_line.map(&:strip).reject { _1.empty? || _1.start_with?("#") }.each do |line|
  args = Shellwords.split(line)
  puts "-> #{line}"
  system(CLI, "--sock", SOCK, *args) or abort "failed: #{line}"
end

puts "done; server #{pid} still running, stop it yourself when the recording is saved"
