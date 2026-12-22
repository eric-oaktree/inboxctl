# frozen_string_literal: true
Demo::Features.define('layouts', 'Rearrange the panes while reading mail', setup: :current) do |s|
  [
    s.shot('Show the opening layout') { s.wait(3) },
    *[
      '( folders / tags ) | message_list | message',
      'message_list / ( folders | tags | message )',
      'folders | ( message_list / message )',
      Demo::Features::BASE_LAYOUT,
    ].each_with_index.map do |layout, i|
      s.shot("Layout #{i + 1}: #{layout}") do
        editor = s.edit(:settings)
        editor.set('layout', layout, table: 'ui'); s.wait(0.8)
        editor.save; s.cue("layout-#{i + 1}-key", timed_by: :last_key)
        editor.close; s.wait(1.2)
        s.select_next; s.wait(0.8)
        s.press('alt-j', '300ms', 'alt-j'); s.wait(1.2)
      end
    end,
  ]
end
