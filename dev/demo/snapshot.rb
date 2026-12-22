#!/usr/bin/env ruby
# frozen_string_literal: true

# A disposable copy of a configuration home and its store.
#
# A demo must never be recorded against the mail someone reads, and two
# demos recorded at once must not be recorded against each other. A
# snapshot answers both: it copies a source configuration home and its
# store into a directory of its own, and carries the socket the window on
# that copy listens on, so a second take running beside it shares nothing.
#
#     snapshot = Demo::Snapshot.take(name: "demo-inbox")
#     snapshot.dir      # /tmp/inboxctl-demo-alex/demo-inbox
#     snapshot.config   # .../config     -> --config-home is snapshot.dir
#     snapshot.db       # .../mail.db    -> --db
#     snapshot.sock     # .../control.sock -> --sock
#
# The store is copied through `sqlite3 .backup`, since the source may have
# a write-ahead log beside it that a plain file copy would leave behind.
#
# Run this file to take one by hand:
#
#     ruby dev/demo/snapshot.rb --name scratch --geometry 1600x1000
#     ruby dev/demo/snapshot.rb --name scratch --remove

require "fileutils"
require "open3"
require "etc"
require "shellwords"

module Demo
  class Snapshot
    # Where snapshots live. One directory per take, so two takes running at
    # once never write to the same file, and the account in the name so two
    # accounts on one machine do not either: the first one to record owns
    # `/tmp/inboxctl-demo`, and the second cannot write in it. A socket
    # under this is still far inside the 104 bytes macOS allows one.
    ROOT = File.expand_path(
      ENV.fetch("DEMO_ROOT") { "/tmp/inboxctl-demo-#{Etc.getlogin || Process.uid}" },
    )

    # The configuration home a snapshot is copied from.
    SOURCE = File.expand_path(ENV.fetch("DEMO_SOURCE", "~/demo"))

    attr_reader :dir, :source

    # Copies `source` into a snapshot of its own and returns it.
    #
    # `name` names the directory, so two scenarios recorded at once each get
    # their own. `unique` adds this process's id to the name, which is what
    # two takes of the *same* scenario need. `keep` reuses whatever the last
    # take left there, for a scenario being written a scene at a time.
    def self.take(name:, source: SOURCE, root: ROOT, unique: false, keep: false)
      directory = File.join(root, unique ? "#{name}-#{Process.pid}" : name)
      new(directory, source: source).stage(keep: keep)
    end

    def initialize(dir, source: SOURCE)
      @dir = File.expand_path(dir)
      @source = File.expand_path(source)
    end

    def config = File.join(dir, "config")
    def db     = File.join(dir, "mail.db")
    def log    = File.join(dir, "inboxctl.log")

    # Inside the snapshot, so the socket is as private to this take as the
    # store is. macOS caps a socket path near 104 bytes, which a directory
    # under /tmp leaves room for.
    def sock = File.join(dir, "control.sock")

    def source_config = File.join(source, "config")
    def source_db     = File.join(source, "mail.db")

    # The command line a window is opened on this snapshot with.
    def launch_args = ["--sock", sock, "--config-home", dir, "--db", db]

    def stage(keep: false)
      unless File.directory?(source_config)
        raise Error, "#{source} has no config directory"
      end
      raise Error, "#{source} has no mail.db" unless File.exist?(source_db)

      FileUtils.mkdir_p(dir)
      # /tmp is a symlink to /private/tmp on macOS, and the window resolves
      # the configuration home it is given. Resolving here too is what lets
      # a script compare a path it built with one the window reports.
      @dir = File.realpath(@dir)
      copy_config(keep: keep)
      copy_store(keep: keep)
      # A socket the last take left behind would be refused as an address
      # already taken, or worse, answered by a window that is still up.
      FileUtils.rm_f(sock)
      self
    end

    # `<w>x<h>+<x>+<y>` as the window state file the application reads on
    # start. A recording wants a known frame; without this a take is
    # whatever size the window was left at last time. `keep` leaves the
    # file the snapshot was copied with.
    def write_geometry(spec)
      return puts "window: whatever #{config} was copied with" if spec.to_s == "keep"

      unless (match = spec.to_s.match(/\A(\d+)x(\d+)(?:\+(-?\d+)\+(-?\d+))?\z/))
        raise Error, "a geometry reads <width>x<height>[+<x>+<y>]; #{spec.inspect} does not"
      end

      width, height, x, y = match.captures.map { _1&.to_f }
      x ||= 240.0
      y ||= 120.0
      path = File.join(config, "inboxctl", "window.toml")
      FileUtils.mkdir_p(File.dirname(path))
      File.write(path, format("x = %.1f\ny = %.1f\nwidth = %.1f\nheight = %.1f\n", x, y, width, height))
      puts "window: #{width.to_i}x#{height.to_i} at #{x.to_i},#{y.to_i}"
      self
    end

    # A file inside the snapshot's configuration, by the path segments
    # under `config/`. This is where a demo reads what the application is
    # about to show it: `snapshot.config_file("inboxctl", "rules")`.
    def config_file(*segments) = File.join(config, *segments)

    def remove
      FileUtils.rm_rf(dir)
      puts "removed #{dir}"
    end

    class Error < StandardError; end

    private

    def copy_config(keep:)
      return puts "config: keeping #{config}" if keep && File.directory?(config)

      FileUtils.rm_rf(config)
      FileUtils.cp_r(source_config, config)
      puts "config: copied #{source_config} -> #{config}"
    end

    def copy_store(keep:)
      return puts "store: keeping #{db}" if keep && File.exist?(db)

      print "store: copying #{source_db} -> #{db} ... "
      FileUtils.rm_f([db, "#{db}-wal", "#{db}-shm"])
      _, err, status = Open3.capture3("sqlite3", source_db, ".backup #{db.shellescape}")
      unless status.success?
        warn "sqlite3 backup failed (#{err.strip}); copying the files instead"
        ["", "-wal", "-shm"].each do |suffix|
          next unless File.exist?("#{source_db}#{suffix}")

          FileUtils.cp("#{source_db}#{suffix}", "#{db}#{suffix}")
        end
      end
      puts "#{(File.size(db) / 1_048_576.0).round(1)} MB"
    end
  end
end

if __FILE__ == $PROGRAM_NAME
  options = { name: "scratch", geometry: nil, remove: false, unique: false, keep: false }
  args = ARGV.dup
  until args.empty?
    case (word = args.shift)
    when "--name" then options[:name] = args.shift
    when "--source" then options[:source] = args.shift
    when "--geometry" then options[:geometry] = args.shift
    when "--unique" then options[:unique] = true
    when "--keep" then options[:keep] = true
    when "--remove" then options[:remove] = true
    when "-h", "--help"
      puts "usage: snapshot.rb [--name <name>] [--source <dir>] [--geometry <WxH+X+Y>]"
      puts "                   [--unique] [--keep] [--remove]"
      exit
    else
      abort "unknown argument: #{word}"
    end
  end

  begin
    if options[:remove]
      Demo::Snapshot.new(File.join(Demo::Snapshot::ROOT, options[:name])).remove
      exit
    end
    snapshot = Demo::Snapshot.take(
      name: options[:name],
      source: options[:source] || Demo::Snapshot::SOURCE,
      unique: options[:unique],
      keep: options[:keep],
    )
    snapshot.write_geometry(options[:geometry]) if options[:geometry]
    puts
    puts "launch a window on it with"
    puts "  target/demo/inboxctl #{snapshot.launch_args.join(" ")}"
  rescue Demo::Snapshot::Error => error
    abort "snapshot: #{error.message}"
  end
end
