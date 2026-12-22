#!/usr/bin/env ruby
# frozen_string_literal: true

# Records a demo of the two rule files working on one sender's mail: search
# for what GitHub sent, file every repository under its own folder with `c
# r`, walk down to the folder holding the most, then restyle the rows with
# `c d` — the reply marker taken off, the `[owner/repo]` bracket colored,
# and a run's verdict drawn as ✅ or ❌ in front of the subject.
#
# `task demo:github` builds the demo binaries and runs this. The harness is
# dev/demo/utils.rb, the editor is driven through dev/demo/editing.rb, and
# dev/remote-control.md describes both.
#
# The store has to hold GitHub notification mail for any of this to be worth
# recording. The generator's filler writes it — roughly a third of what it
# composes is the forge — so a store built from
# ../inboxctl-generator/scenarios/demo.toml carries a few hundred of these
# under a dozen or so repositories. The generator sends everything from
# `notifications@not-github.com`, never github.com, which is what the query
# and the rule below name.
#
# The keys are the application's own: `/` searches, `c r` opens the rules
# file, `c d` the display rules, `g` goes to a folder, `Ctrl-L` unfolds the
# selected one and `Ctrl-J` steps to the next. See docs/basics.md,
# docs/message-rules.md and docs/display-rules.md.

require_relative "demo/utils"

# One hand types the whole take: the search, both files, and nothing typed
# twice the same way. The seed is what lets a recording be made again.
TYPIST = Demo::Typing::Typist.new(
  seed: 20260904,
  wpm: 165,
  variation: 0.13,
  error_rate: 0.0,
  hesitation_rate: 0.0,
  overlay: false,
)

# What the search box is given. The address fields segment on `@` and `.`,
# so the host on its own matches every notification without the mailbox in
# front of it.
QUERY = "from:not-github.com"

# The folder the filing rule builds under, and the rule itself.
#
# The subject grammar is GitHub's: `[owner/repo] <title> (PR #2409)`, with a
# `Re: ` in front of every message after the first. The captures name the
# two halves of the slug, `sort count` ranks the folders they expand to with
# the fullest first — repos inside an org, and the orgs among themselves —
# and that ranking is what the walk below rides down.
ROOT = "GitHub"
FILE_RULE =
  'from:notifications@not-github.com ' \
  'subject:/^(?:Re: )?\[(?<owner>[^\/\]]+)\/(?<repo>[^\]]+)\]/ ' \
  "-> file #{ROOT}/${owner}/${repo} sort count"

# The display rules, in the order they are written. `match` actions run in
# file order over the text the ones before them left, so the reply marker
# goes first and the bracket is colored after — by then it is the head of
# the subject rather than something a `Re: ` hides.
#
# The two verdict lines carry emoji, which arrive as a single-character
# press like any other letter.
DISPLAY_RULES = [
  "folder:#{ROOT} -> match:msg /^Re: / replace \"\", match:msg /\\[[^\\]]+\\]/ color cyan",
  "folder:#{ROOT} subject:\"Run succeeded\" -> prefix:msg ✅",
  "folder:#{ROOT} subject:\"Run failed\" -> prefix:msg ❌",
].freeze

def scene(title, &block)
  Demo::Scene.taken_from(TYPIST, title, &block)
end

# The marked kind of press: a plate at the foot of the window naming what
# was pressed, which is the point of a demo of keyboard work.
def marked(typist, *keys)
  typist.command("send-keys-overlay", *keys)
end

# What the typist writes, played at the window as it is written. A live
# scene needs this because the presses around it depend on what the window
# answered; `Demo::Scene.taken_from` cannot ask.
def typed(session, text)
  before = TYPIST.commands.length
  TYPIST.type(text)
  (TYPIST.commands[before..] || []).each { session.control(*_1) }
end

# The folders the filing rule made, as `{path => count}`: everything under
# the root, and nothing else the store holds.
def filed_under(session, root)
  session.folders.select { |path, _| path.start_with?("#{root}/") }
end

# The branch at `depth` with the largest leaf count, matching `sort count`.
def fullest(filed, depth)
  filed
    .group_by { |path, _| path.split("/").take(depth).join("/") }
    .select { |path, _| path.split("/").length == depth }
    .transform_values { |group| group.map(&:last).max }
    .max_by(&:last)
end

SCENES = [
  Demo::Scene.live("Search for the mail GitHub sent") do |session|
    session.press("/")
    session.wait(0.4)
    typed(session, QUERY)
    session.wait(0.3)
    session.press("enter")
    session.wait(1.6)
    view = session.status["view"]
    puts "      #{view["title"]}: #{view["rows"]} row(s)"
  end,

  # Written against the live window: where the cursor arrives in the rules
  # file depends on how the file wraps in the pane it is drawn in.
  Demo::Scene.live("Write a rule filing each repository under its own folder") do |session|
    rules = Demo::Editing.open(session, :rules, typist: TYPIST)
    puts "      rules: #{rules.line_count} line(s) in #{rules.path}"
    session.wait(0.7)

    rules.append_line(FILE_RULE)
    session.wait(0.7)
    rules.save
    session.wait(0.5)
    rules.close
  end,

  Demo::Scene.live("Wait for the pass to file it") do |session|
    # The rules run over the whole store behind the editor, and how long
    # that takes is the store's business. The take waits for the folders to
    # exist rather than guessing at a number.
    filed = session.wait_until("#{ROOT} to be filled", timeout: 180) do
      found = filed_under(session, ROOT)
      found unless found.empty?
    end
    org, org_count = fullest(filed, 2)
    repo, repo_count = fullest(filed, 3)
    puts "      #{filed.length} folder(s) under #{ROOT}, " \
         "#{filed.values.sum} message(s)"
    puts "      fullest: #{org} with #{org_count}, #{repo} with #{repo_count}"
    session.wait(0.8)
  end,

  scene("Open the folder the rule made") do |t|
    marked(t, "g")
    t.wait(0.4)
    t.type(ROOT)
    t.wait(0.4)
    marked(t, "enter")
    t.wait(1.4)
  end,

  Demo::Scene.live("Walk down to the repository holding the most") do |session|
    # `sort count` puts the fullest first at every level, so the step down
    # is the same press twice: unfold what is selected, take the first
    # child. Unfolding is what makes the second Ctrl-J land inside the org
    # rather than on the org beside it.
    filed = filed_under(session, ROOT)
    2.times do
      session.press("ctrl-l")
      session.wait(0.5)
      session.press("ctrl-j")
      session.wait(0.9)
      puts "      #{session.status.dig("view", "title")}"
    end

    expected, count = fullest(filed, 3)
    title = session.status.dig("view", "title")
    if title.to_s.include?(expected.split("/").last)
      puts "      landed on #{expected}, #{count} message(s)"
    else
      warn "  ? #{title.inspect} is not #{expected.inspect}, the fullest repository"
    end
    session.wait(0.6)
  end,

  Demo::Scene.live("Restyle the rows with display rules") do |session|
    rules = Demo::Editing.open(session, :display_rules, typist: TYPIST)
    puts "      display rules: #{rules.line_count} line(s) in #{rules.path}"
    session.wait(0.7)

    # One line at a time, saved as it goes: each save restyles the list
    # behind the editor, so the take shows the reply markers going, then the
    # bracket coloring, then the verdicts, rather than all three at once.
    DISPLAY_RULES.each do |line|
      rules.append_line(line)
      rules.save
      puts "      + #{line}"
      session.wait(1.1)
    end

    session.wait(0.5)
    rules.close
    session.wait(0.8)
  end,

  scene("Read down the restyled list") do |t|
    t.press("j")
    t.wait(0.7)
    t.press("j")
    t.wait(0.7)
    marked(t, "alt-j", Demo::Typing.duration(0.25), "alt-j")
    t.wait(0.7)
    t.press("j")
    t.wait(0.8)
    t.press("k", "k")
    t.wait(1.0)
  end,
].freeze

Demo.record(name: "demo-github-rules", scenes: SCENES)
