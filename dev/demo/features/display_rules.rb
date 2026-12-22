# frozen_string_literal: true
Demo::Features.define('display-rules', 'Rewrite subjects and emphasize run results', setup: :current) do |s|
  [
    s.shot('Show the original subjects') { s.wait(2) },
    s.shot('Remove reply prefixes and color repository names') do
      editor = s.edit(:display_rules)
      editor.append_line('from:notifications@not-github.com -> match:msg /^Re: / replace "", match:msg /\[[^\]]+\]/ color cyan')
      s.cue('subject-rule-written'); s.wait(1)
      editor.save; s.cue('subject-style-key', timed_by: :last_key)
      editor.close; s.wait(2.5)
    end,
    s.shot('Show successful runs in green and failed runs in red') do
      editor = s.edit(:display_rules)
      ['from:notifications@not-github.com subject:"Run succeeded" -> prefix:msg PASS, color:msg green',
       'from:notifications@not-github.com subject:"Run failed" -> prefix:msg FAIL, color:msg red'].each do |rule|
        editor.append_line(rule); s.wait(0.6)
        editor.save; s.cue('verdict-style-key', timed_by: :last_key); s.wait(1.5)
      end
      editor.close
      s.cue('styled-list'); s.wait(2)
    end,
    s.shot('Read the restyled list') do
      2.times { s.select_next; s.wait(0.8) }
      s.wait(1.5)
    end,
  ]
end
