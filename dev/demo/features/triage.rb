# frozen_string_literal: true
Demo::Features.define('triage', 'Mark, move, flag, archive and undo') do |s|
  marked = []
  [
    s.shot('Mark three messages') do
      3.times do |i|
        marked << s.status.dig('selected', 'id')
        s.press('space')
        s.wait_until("#{i + 1} marked messages") { _1.dig('view', 'marked') == i + 1 }
        s.wait(0.6)
      end
      s.cue('messages-marked'); s.wait(2)
    end,
    s.shot('Move the marked messages') do
      s.press('m', '250ms', 'v'); s.wait(0.5)
      s.type_text('Transactional'); s.wait(0.5); s.press('enter')
      s.cue('move-key', timed_by: :last_key)
      s.wait_until('marked messages in Transactional') do
        ids = marked.map { Integer(_1) }.join(',')
        s.sql("SELECT DISTINCT p.message_id FROM placements p JOIN folders f ON f.id = p.folder_id " \
              "WHERE p.message_id IN (#{ids}) AND f.path = 'Transactional'").length == marked.length
      end
      s.press('escape', overlay: false)
      s.cue('messages-moved'); s.wait(3)
    end,
    s.shot('Flag another message green') do
      s.press('shift-k')
      s.press('m', '250ms', 'f', '400ms', '3')
      s.cue('flag-key', timed_by: :last_key); s.wait(2.5)
    end,
    s.shot('Archive and undo') do
      id = Integer(s.status.dig('selected', 'id'))
      placement_query = "SELECT f.path FROM placements p JOIN folders f ON f.id = p.folder_id " \
                        "WHERE p.message_id = #{id} ORDER BY f.path"
      original = s.sql(placement_query)
      s.press('m', '250ms', 'a'); s.cue('archive-key', timed_by: :last_key)
      s.wait_until('archive changing the message folders') { s.sql(placement_query) != original }
      s.wait(2)
      s.press('u'); s.cue('undo-key', timed_by: :last_key)
      s.wait_until('undo restoring the message folders') { s.sql(placement_query) == original }
      s.cue('archive-undone'); s.wait(2)
    end,
    s.shot('Show the destination folder') do
      s.folder('Transactional'); s.cue('filed-messages'); s.wait(3)
    end,
  ]
end
