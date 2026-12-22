# frozen_string_literal: true

# The third-party notices the About window shows. One block per license:
# the crates under it, the copyright lines their license files carry, and
# the license text once. Only crates linked into the shipped binary count;
# build scripts and proc-macros run on the developer's machine and never
# ship. The texts are read from the crates as vendored in the registry,
# the one place the wording is available offline.
#
# `task licenses` runs this.

require "json"

LICENSES_OUTPUT = "assets/third-party-licenses.md"

# What the graph is resolved with. The shipped binary has the editor
# backends; a feature left out here would leave its crates out of the
# notices.
LICENSES_FEATURES = %w[external-editors].freeze

# For a crate offered under several licenses ("MIT OR Apache-2.0") the
# first of these it offers is the one taken. Shortest notice first.
LICENSE_PREFERENCE = %w[
  0BSD Unlicense CC0-1.0 MIT ISC BSD-2-Clause BSD-3-Clause Zlib X11 BSL-1.0
  Unicode-3.0 Apache-2.0 MPL-2.0
].freeze

# The file names crates use for each license, checked in order.
LICENSE_FILE_HINTS = {
  "MIT" => %w[LICENSE-MIT LICENSE.MIT MIT-LICENSE],
  "Apache-2.0" => %w[LICENSE-APACHE LICENSE.APACHE],
  "Zlib" => %w[LICENSE-ZLIB LICENSE.ZLIB],
  "Unicode-3.0" => %w[LICENSE-UNICODE LICENSE.UNICODE],
  "BSD-3-Clause" => %w[LICENSE-BSD LICENSE.BSD],
  "BSD-2-Clause" => %w[LICENSE-BSD LICENSE.BSD],
  "Unlicense" => %w[UNLICENSE],
  "MPL-2.0" => %w[LICENSE-MPL LICENSE.MPL],
}.freeze

# "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT" -> the licenses the
# notice has to carry. Every AND side is kept; within an OR the preferred
# one is taken. A license nothing in LICENSE_PREFERENCE names (GPL, LGPL,
# BSL variants) is never picked when there is an alternative.
def licenses_to_carry(expression)
  expression.gsub("/", " OR ").split(/\s+AND\s+/).map do |side|
    options = side.delete("()").split(/\s+OR\s+/).map { |option| option.sub(/\s+WITH\s+.*/, "").strip }
    LICENSE_PREFERENCE.find { |preferred| options.include?(preferred) } || options.first
  end.uniq
end

# The copyright lines of a license file. The grant text mentions
# copyright too ("THE ABOVE COPYRIGHT NOTICE", "(c) You must retain",
# Apache's "Copyright [yyyy]" template); only a line that names an owner
# is a notice.
def copyright_lines(body)
  body.lines.map(&:strip).select do |line|
    line.match?(/\A(Copyright\b|\((c|C)\) [0-9A-Z]|©)/) &&
      !line.match?(/notice|licen[cs]e|derivative|retain|yyyy|:\z/i) &&
      line != line.upcase
  end
end

puts "reading the dependency graph..."
metadata = JSON.parse(
  `cargo metadata --format-version 1 --locked --features #{LICENSES_FEATURES.join(",")}`
)
abort "cargo metadata failed" unless $?.success?

packages = metadata["packages"].to_h { |package| [package["id"], package] }
nodes = metadata.dig("resolve", "nodes").to_h { |node| [node["id"], node] }
root = metadata.dig("resolve", "root")

# Walk normal dependencies from the root, for every target the lock file
# covers. A build or dev dependency is not followed; a proc-macro is
# named but its own dependencies are not, since none of them link.
proc_macro = ->(id) { packages[id]["targets"].any? { |target| target["kind"].include?("proc-macro") } }
linked = {}
queue = [root]
until queue.empty?
  id = queue.shift
  next if linked.key?(id)
  linked[id] = true
  next if proc_macro.call(id)
  nodes[id]["deps"].each do |dep|
    next unless dep["dep_kinds"].any? { |kind| kind["kind"].nil? }
    queue << dep["pkg"]
  end
end
linked.delete(root)
# A path crate (crates/) is first-party: no source, no license, no notice.
# Its own registry dependencies were walked above and stay.
linked.reject! { |id, _| packages[id]["source"].nil? }
shipped = linked.keys.map { |id| packages[id] }.sort_by { |package| [package["name"], package["version"]] }
puts "#{shipped.size} crates linked (#{packages.size - 1} in the lock file)"

# license => { names:, notices:, text:, extras: }
blocks = Hash.new { |hash, key| hash[key] = { names: [], notices: [], text: nil, extras: [] } }
shipped.each do |package|
  dir = File.dirname(package["manifest_path"])
  files = Dir.glob(File.join(dir, "{LICENSE,LICENCE,COPYING,UNLICENSE}*")).select { |path| File.file?(path) }
  files << File.join(dir, package["license_file"]) if package["license_file"]
  read = ->(path) { File.read(path, encoding: "UTF-8", invalid: :replace, undef: :replace).strip }

  expression = package["license"]
  if expression.nil? || expression.empty?
    # No SPDX expression: the license file is the license. Its first
    # line names it well enough to head a block.
    abort "#{package["name"]}: neither license nor license-file" if files.empty?
    body = read.call(files.first)
    block = blocks[body.lines.first.strip]
    block[:names] << package["name"]
    block[:text] ||= body
    next
  end

  licenses_to_carry(expression).each do |license|
    block = blocks[license]
    block[:names] << package["name"]
    hints = LICENSE_FILE_HINTS.fetch(license, [])
    path = files.find { |file| hints.any? { |hint| File.basename(file).casecmp?(hint) } }
    # A crate under one license names it however it likes; a crate under
    # several is only read for the file that names this one.
    path ||= files.first if licenses_to_carry(expression).size == 1 && files.size == 1
    next unless path
    body = read.call(path)
    block[:notices].concat(copyright_lines(body))
    block[:text] ||= body
  end

  # Apache asks for NOTICE files to travel with the text.
  Dir.glob(File.join(dir, "NOTICE*")).each do |path|
    blocks["Apache-2.0"][:extras] << "#{package["name"]}:\n#{read.call(path)}"
  end
end

out = []
out << "# Third-Party Licenses"
out << ""
out << "inboxctl links the open-source crates below. Each block names the"
out << "crates under one license, the copyright notices they carry, and the"
out << "license text."
blocks.sort_by { |license, block| [-block[:names].uniq.size, license] }.each do |license, block|
  out << ""
  out << "## #{license}"
  out << ""
  out << block[:names].uniq.join(", ")
  notices = block[:notices].uniq
  unless notices.empty?
    out << ""
    out.concat(notices)
  end
  block[:extras].each do |extra|
    out << ""
    out.concat(extra.split("\n").map(&:rstrip))
  end
  out << ""
  if block[:text]
    # The copyright lines the text was read from are already listed above.
    body = block[:text].lines.map(&:rstrip).reject { |line| notices.include?(line.strip) }
    out << "```"
    # A fence inside a license text would end the block early.
    out.concat(body.map { |line| line.gsub(/^`{3,}/, "'''") })
    out << "```"
  else
    out << "(no crate under this license ships its text)"
  end
end
out << ""

generated = out.join("\n").gsub(/\n{3,}/, "\n\n")
if File.exist?(LICENSES_OUTPUT) && File.read(LICENSES_OUTPUT) == generated
  puts "#{LICENSES_OUTPUT} is up to date"
else
  File.write(LICENSES_OUTPUT, generated)
  puts "wrote #{LICENSES_OUTPUT} (#{generated.lines.size} lines)"
end
