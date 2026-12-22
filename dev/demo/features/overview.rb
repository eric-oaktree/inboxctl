# frozen_string_literal: true
module Demo::Features
  # The first rule the film shows: every folder holding unread mail takes
  # a number, drawn in blue. It is one line, it needs no explaining, and
  # the sidebar fills with numbers the moment it is saved.
  COUNT_RULE = 'is:unread -> count text blue'
end

Demo::Features.define('overview', 'Read mail with the keyboard') do |s|
  [
    s.shot('Show the inbox') { s.wait(2) },
    # The iam8bit one, because its pictures are at the top: the Nautilus
    # issue is a column of links and the reader would be showing text.
    s.shot('Open a newsletter') do
      s.select_from('iam8bit.com')
      s.cue('newsletter-open'); s.wait(2.5)
      s.press('alt-j', '400ms', 'alt-j'); s.wait(1.5)
      s.press('alt-k', '400ms', 'alt-k'); s.wait(0.5)
    end,
    s.shot('Count the unread mail beside every folder') do
      editor = s.edit(:rules)
      editor.append_line(Demo::Features::COUNT_RULE)
      s.cue('count-rule-written'); s.wait(0.8)
      editor.save; s.cue('count-rule-key', timed_by: :last_key)
      editor.close
      s.wait_until('the folder counts arriving', timeout: 120) do
        _1.dig('view', 'counted').to_i.positive?
      end
      s.cue('counts-shown'); s.wait(2.5)
    end,
    s.shot('Read on down the inbox') do
      s.select_from('terminaltrove.com')
      s.cue('message-selected'); s.wait(2)
      2.times { s.select_next; s.wait(1.2) }
      s.press('alt-j', '350ms', 'alt-j'); s.wait(1.5)
      s.press('alt-k', '350ms', 'alt-k'); s.wait(0.5)
    end,
    s.shot('Switch folders and return to the inbox') do
      s.folder('Transactional'); s.cue('folder-changed'); s.wait(2)
      s.folder('INBOX'); s.wait(3)
    end,
  ]
end
