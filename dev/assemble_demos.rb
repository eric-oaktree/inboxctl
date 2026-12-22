#!/usr/bin/env ruby
# frozen_string_literal: true
require_relative 'demo/assembly'
Demo::Assembly.run(ARGV) if $PROGRAM_NAME == __FILE__
