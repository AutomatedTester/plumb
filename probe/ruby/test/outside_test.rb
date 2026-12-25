# frozen_string_literal: true

require "minitest/autorun"
require_relative "fake_daemon"
require_relative "fake_proxy"

# What a service asks of other machines: through Spul's proxy, or refused.
# The hosts here end in .test, which no name server knows, and the addresses
# are ones kept for documents, so nothing is reached if the probe lets it go.
class OutsideTest < Minitest::Test
  ADDRESS = "192.0.2.1"

  def blocked(peer) = peer.messages.select { |m| m["type"] == "blocked" }.map { |m| [m["host"], m["port"]] }

  # Runs `script` with a server of this machine's at `port`, and returns what
  # it printed and what the probe said it refused.
  def refused(script)
    here = TCPServer.new("127.0.0.1", 0)
    refused = nil
    out = FakeDaemon.run("port = #{here.addr[1]}\n#{script}\n$stdin.gets\nputs :end") do |daemon, peer|
          printed = read_to_done(daemon)
      peer.ask("clock.now")
      refused = [printed, blocked(peer)]
      daemon.go_on
    end
    assert_equal "end\n", out
    refused
  ensure
    here&.close
  end

  def read_to_done(daemon)
    printed = []
    until (line = daemon.line(30)) == "done"
      flunk("the program ended: #{printed.join("\n")}") unless line
      printed << line
    end
    printed
  end

  def attempt(code) = "begin; #{code}; puts :connected; rescue => e; puts e.class; end\n"

  def test_refuses_each_way_to_connect_to_another_machine
    ways = [
      "TCPSocket.new('smtp.shop.test', 587)", "TCPSocket.open('smtp.shop.test', 587, connect_timeout: 1)",
      "TCPSocket.new('smtp.shop.test', 'smtp')", "Socket.tcp('smtp.shop.test', 587)",
      "Socket.tcp('#{ADDRESS}', 25, connect_timeout: 1)", "Addrinfo.tcp('#{ADDRESS}', 25).connect(timeout: 1)",
      "Socket.new(:INET, :STREAM).connect(Socket.sockaddr_in(25, '#{ADDRESS}'))",
      "Socket.new(:INET, :STREAM).connect_nonblock(Socket.sockaddr_in(25, '#{ADDRESS}'), exception: false)"
    ]
    printed, refused = refused("#{ways.map { |way| attempt(way) }.join}puts :done")
    assert_equal ["Errno::ECONNREFUSED"] * ways.size, printed
    name = ["smtp.shop.test", 587]
    address = [ADDRESS, 25]
    assert_equal [name, name, ["smtp.shop.test", 25], name, address, address, address, address], refused
  end

  def test_refuses_mail_sent_by_smtp
    printed, refused = refused("require 'net/smtp'\n#{attempt("Net::SMTP.start('smtp.shop.test', 587) { }")}puts :done")
    assert_equal [["Errno::ECONNREFUSED"], [["smtp.shop.test", 587]]], [printed, refused]
  end

  def test_connects_to_this_machine
    ways = [
      "TCPSocket.new('localhost', port)", "TCPSocket.new('127.0.0.1', port)", "TCPSocket.new(nil, port)", "TCPSocket.new('0.0.0.0', port)",
      "Socket.tcp('localhost', port)", "Socket.tcp('127.0.0.1', port)", "Addrinfo.tcp('127.0.0.1', port).connect",
      "Socket.new(:INET, :STREAM).connect(Socket.sockaddr_in(port, '127.0.0.1'))",
      "TCPServer.new('127.0.0.1', 0)",
      # Sends nothing: how a program finds out its own address.
      "UDPSocket.new.connect('#{ADDRESS}', 9)"
    ]
    # Where the machine has no network, a datagram has no way out either.
    ways.pop if Socket.ip_address_list.all? { |address| address.ipv4_loopback? || address.ipv6? }
    printed, refused = refused("#{ways.map { |way| attempt(way) }.join}puts :done")
    assert_equal [["connected"] * ways.size, []], [printed, refused]
  end

  def test_connects_through_a_socket_file
    skip "Windows has no socket files" if Gem.win_platform?
    printed, refused = refused(<<~RUBY)
      require "tmpdir"
      Dir.mktmpdir do |dir|
        UNIXServer.open(dir + "/s") do
          #{attempt("UNIXSocket.new(dir + '/s')")}
          #{attempt("Socket.unix(dir + '/s')")}
        end
      end
      puts :done
    RUBY
    assert_equal [%w[connected connected], []], [printed, refused]
  end

  # Runs `script`, which asks for one URL, and returns what the proxy was
  # asked and what the probe refused.
  def through_the_proxy(script)
    FakeProxy.run do |proxy|
      asked = refused = nil
      FakeDaemon.run("#{script}\nputs :done\n$stdin.gets", env: proxy.env) do |daemon, peer|
        read_to_done(daemon) # Ruby may warn of a library before it.
        peer.ask("clock.now")
        asked = Array.new(proxy.asked.size) { proxy.asked.pop }
        refused = blocked(peer)
        daemon.go_on
      end
      assert_empty refused
      return asked
    end
  end

  URL = "https://api.shop.test/a"

  # Each client as an application would use it, and with proxy settings and
  # certificates of its own where it takes them.
  {
    net_http: "require 'net/http'; Net::HTTP.get(URI('#{URL}'))",
    net_http_told_to_use_no_proxy: <<~RUBY,
      require "net/http"
      Net::HTTP.start("api.shop.test", 443, nil, use_ssl: true) { |http| http.get("/a") }
    RUBY
    net_http_with_a_proxy_of_its_own: <<~RUBY,
      require "net/http"
      Net::HTTP.start("api.shop.test", 443, "proxy.shop.test", 3128, "me", "secret", use_ssl: true) { |http| http.get("/a") }
    RUBY
    net_http_with_a_file_of_certificates: <<~RUBY,
      require "net/http"
      Net::HTTP.start("api.shop.test", 443, use_ssl: true, ca_file: ENV["THEIRS"]) { |http| http.get("/a") }
    RUBY
    net_http_with_a_store_of_certificates: <<~RUBY,
      require "net/http"
      store = OpenSSL::X509::Store.new
      store.add_file(ENV["THEIRS"])
      2.times { Net::HTTP.start("api.shop.test", 443, use_ssl: true, cert_store: store) { |http| http.get("/a") } }
    RUBY
    faraday: "require 'faraday'; Faraday.get('#{URL}')",
    faraday_with_settings_of_its_own: <<~RUBY,
      require "faraday"
      Faraday.new(ssl: { ca_file: ENV["THEIRS"] }, proxy: "http://proxy.shop.test:3128").get("#{URL}")
    RUBY
    stripe: <<~RUBY,
      require "stripe"
      Stripe.api_key = "sk_test_none"
      Stripe.api_base = "https://api.shop.test"
      Stripe::Customer.retrieve("cus_1")
    RUBY
    http: "require 'http'; HTTP.get('#{URL}').to_s",
    http_with_settings_of_its_own: <<~RUBY,
      require "http"
      HTTP.via("proxy.shop.test", 3128).get("#{URL}", ssl: { ca_file: ENV["THEIRS"] }).to_s
    RUBY
    http_without_tls: "require 'http'; HTTP.get('http://api.shop.test/a').to_s",
    excon: "require 'excon'; Excon.get('#{URL}')",
    excon_with_a_file_of_certificates: "require 'excon'; Excon.get('#{URL}', ssl_ca_file: ENV['THEIRS'])"
  }.each do |client, script|
    define_method("test_#{client}_goes_through_the_proxy") do
      asked = {
        net_http_with_a_store_of_certificates: ["GET #{URL}"] * 2, http_without_tls: ["GET http://api.shop.test/a"],
        stripe: ["GET https://api.shop.test/v1/customers/cus_1?"]
      }.fetch(client, ["GET #{URL}"])
      assert_equal asked, through_the_proxy(script)
    end
  end

  def test_requests_to_this_machine_do_not_go_through_the_proxy
    here = TCPServer.new("127.0.0.1", 0)
    answering = Thread.new do
      3.times do
        client = here.accept
        client.gets("\r\n\r\n")
        client.write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
        client.close
      end
    end
    assert_equal [], through_the_proxy(<<~RUBY)
      require "http"
      require "net/http"
      url = "http://localhost:#{here.addr[1]}/a"
      raise "no" unless [Net::HTTP.get(URI(url)), HTTP.get(url).to_s, Net::HTTP.start("127.0.0.1", #{here.addr[1]}, nil) { |http| http.get("/a").body }] == %w[ok ok ok]
    RUBY
    answering.join
  ensure
    here&.close
  end

  # The proxy's certificate is for what goes through the proxy only.
  def test_a_server_on_this_machine_is_checked_as_the_service_asks
    asked = through_the_proxy(<<~RUBY)
      require "net/http"
      proxy = URI(ENV["https_proxy"])
      server = TCPServer.new("127.0.0.1", 0)
      Thread.new do
        relayed = server.accept
        up = TCPSocket.new(proxy.host, proxy.port)
        up.write("CONNECT localhost:443 HTTP/1.1\\r\\n\\r\\n")
        up.gets("\\r\\n\\r\\n")
        Thread.new { IO.copy_stream(relayed, up) }
        IO.copy_stream(up, relayed)
      end
      begin
        Net::HTTP.start("localhost", server.addr[1], use_ssl: true, ca_file: ENV["THEIRS"]) { |http| http.get("/a") }
        raise "connected"
      rescue OpenSSL::SSL::SSLError
        nil
      end
    RUBY
    assert_match(/\Alocalhost:443: .*unknown ca/, asked.join)
  end
end
