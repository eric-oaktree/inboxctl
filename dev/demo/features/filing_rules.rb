# frozen_string_literal: true
module Demo::Features
  FILING_RULE = 'from:notifications@not-github.com ' \
                'subject:/^(?:Re: )?\[(?<owner>[^\/\]]+)\/(?<repo>[^\]]+)\]/ ' \
                '-> file GitHub/${owner}/${repo} sort count'
end

Demo::Features.define('filing-rules', 'File GitHub mail by owner and repository', setup: :current) do |s|
  [
s.shot('Find mail from Alex') do
  s.query('from:Alex'); s.wait(2)
end,
s.shot('File Alex into a VIP folder') do
  editor = s.edit(:rules)
  editor.append_line('from:Alex -> file VIP/Alex')
  s.cue('vip-rule-written'); s.wait(1)
  editor.save; editor.close
  s.wait_until('VIP/Alex has messages', timeout: 120) { s.folders.fetch('VIP/Alex', 0).positive? }
  s.folder('VIP/Alex')
  s.cue('vip-folder-open'); s.wait(3)
end,
s.shot('Find the GitHub notifications') do
  s.query(Demo::Features::GITHUB, minimum: 8); s.wait(2)
end,
    s.shot('Write a filing rule') do
      editor = s.edit(:rules)
      s.cue('rule-editor-open'); s.wait(1)
      editor.append_line(Demo::Features::FILING_RULE)
      s.cue('rule-written'); s.wait(3)
      editor.save
      s.cue('rule-save-key', timed_by: :last_key)
      editor.close
    end,
    s.shot('Wait for the folders and open the busiest repository') do
      filed = s.wait_until('repository folders', timeout: 180) do
        rows = s.folders.select { |path, count| path.start_with?('GitHub/') && path.count('/') == 2 && count.positive? }
        rows unless rows.empty?
      end
      s.cue('folders-created')
      path, = filed.max_by { |_, count| count }
      s.folder(path)
      s.cue('repository-open'); s.wait(4)
    end,
    s.shot('Read messages grouped by the rule') do
      s.press('j', '800ms', 'j', '800ms', 'k'); s.wait(3)
    end,
  ]
end
