-- SPDX-License-Identifier: Apache-2.0
-- The netlists of `units.rs` under nvc (issue 2231). What a unit or its child
-- drives is brought to ones, so that a second driver at 0 would make it 'X';
-- what nothing drives is 0 and not 'U'.
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;

entity undriven_tb is
end entity;

architecture t of undriven_tb is
  signal clk, rst : std_logic := '0';
  signal one : std_logic := '1';
  signal ones4 : unsigned(3 downto 0) := (others => '1');
  signal ones8 : unsigned(7 downto 0) := (others => '1');
  signal look_ready, look_q : std_logic;
  signal outer_ready, outer_q, outer_spare : std_logic;
  signal room_valid, room_q : std_logic;
  signal room_data, unset_q, unset_spare : unsigned(7 downto 0);
  signal whole_irq, carry_irq, idle_irq, halves_irq : std_logic;
  signal whole_data, carry_data, idle_data, halves_data, idle_n :
    unsigned(3 downto 0);
  signal sends_ready, sends_valid, passes_ready, passes_valid : std_logic;
  signal sends_data, passes_data : unsigned(7 downto 0);
begin
  clk <= not clk after 5 ns when now < 200 ns else '0';
  u1 : entity work.look port map (clk => clk, rst => rst, inp_data => ones8,
    inp_valid => one, inp_ready => look_ready, q => look_q);
  u2 : entity work.outer port map (clk => clk, rst => rst, inp_data => ones8,
    inp_valid => one, inp_ready => outer_ready, q => outer_q,
    spare => outer_spare);
  u3 : entity work.room port map (clk => clk, rst => rst, a => one,
    out_data => room_data, out_valid => room_valid, out_ready => one,
    q => room_q);
  u4 : entity work.unset port map (clk => clk, rst => rst, a => ones8,
    q => unset_q, spare => unset_spare);
  u5 : entity work.whole port map (clk => clk, rst => rst, a => ones4,
    q_irq => whole_irq, q_data => whole_data);
  u6 : entity work.carry port map (clk => clk, rst => rst, a => ones4,
    q_irq => carry_irq, q_data => carry_data);
  u7 : entity work.idle port map (clk => clk, rst => rst, a => ones4,
    q_irq => idle_irq, q_data => idle_data, n => idle_n);
  u8 : entity work.halves port map (clk => clk, rst => rst, a => one,
    q_irq => halves_irq, q_data => halves_data);
  u9 : entity work.sends port map (clk => clk, rst => rst, inp_data => ones8,
    inp_valid => one, inp_ready => sends_ready, out_data => sends_data,
    out_valid => sends_valid, out_ready => one);
  u10 : entity work.passes port map (clk => clk, rst => rst,
    inp_data => ones8, inp_valid => one, inp_ready => passes_ready,
    out_data => passes_data, out_valid => passes_valid, out_ready => one);

  process
    procedure is_bit(name : string; got, want : std_logic) is
    begin
      assert got = want
        report name & " is " & std_logic'image(got) & " and not "
          & std_logic'image(want) severity failure;
    end procedure;
    procedure is_all(name : string; got : unsigned; want : std_logic) is
    begin
      for i in got'range loop
        is_bit(name & "(" & integer'image(i) & ")", got(i), want);
      end loop;
    end procedure;
  begin
    wait for 102 ns;
    -- Nothing drives these.
    is_bit("look.inp_ready", look_ready, '0');
    is_bit("outer.inp_ready", outer_ready, '0');
    is_bit("outer.spare", outer_spare, '0');
    is_bit("room.out_valid", room_valid, '0');
    is_all("room.out_data", room_data, '0');
    is_all("unset.spare", unset_spare, '0');
    is_bit("idle.q_irq", idle_irq, '0');
    is_all("idle.q_data", idle_data, '0');
    is_all("halves.q_data", halves_data, '0');
    -- And these have one driver.
    is_bit("look.q", look_q, '1');
    is_bit("outer.q", outer_q, '1');
    is_bit("room.q", room_q, '1');
    is_all("unset.q", unset_q, '1');
    is_bit("whole.q_irq", whole_irq, '1');
    is_all("whole.q_data", whole_data, '1');
    is_bit("carry.q_irq", carry_irq, '1');
    is_all("carry.q_data", carry_data, '1');
    is_all("idle.n", idle_n, '1');
    is_bit("halves.q_irq", halves_irq, '1');
    is_bit("sends.inp_ready", sends_ready, '1');
    is_bit("sends.out_valid", sends_valid, '1');
    is_all("sends.out_data", sends_data, '1');
    is_bit("passes.inp_ready", passes_ready, '1');
    is_bit("passes.out_valid", passes_valid, '1');
    is_all("passes.out_data", passes_data, '1');
    report "all outputs are as they should be";
    wait;
  end process;
end architecture;
