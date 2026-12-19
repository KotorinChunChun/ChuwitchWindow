import { invoke } from "@tauri-apps/api/core";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { MonitorMap } from "./MonitorMap";
import { createConfig } from "../test/fixtures";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
afterEach(cleanup);

function display(id: number, left: number, top: number) {
    const area = { left, top, right: left + 1920, bottom: top + 1080 };
    return {
        name: `M${id}`, display_number: id, monitor_area: area, work_area: area,
        hmonitor: id, is_primary: id === 1, manufacturer: "", serial_number: "",
    };
}

it("巡回の前後を物理方向で示し、表示だけでは設定を変更しない", async () => {
    const monitors = [display(1, 0, 0), display(2, 1920, 0), display(3, 0, -1080)];
    const config = createConfig({ monitor_order: ["M1", "M3", "M2"] });
    vi.mocked(invoke).mockResolvedValue([[1, 3], [3, 2], [2, 1]]);
    const onChange = vi.fn();
    render(<MonitorMap monitors={monitors} config={config} onChange={onChange} />);
    const first = await screen.findByRole("button", { name: /モニター 1、前 → 2\s+次 ↑ 3/ });
    expect(invoke).toHaveBeenCalledWith("rotation_routes_cmd", { monitors, order: config.monitor_order, groups: null });
    expect(screen.queryByText(/前 → 2/)).toBeNull();
    fireEvent.mouseEnter(first);
    expect(screen.getByText(/前 → 2/)).toBeInTheDocument();
    fireEvent.mouseLeave(first);
    expect(screen.queryByText(/前 → 2/)).toBeNull();
    fireEvent.focus(first);
    expect(screen.getByText(/次 ↑ 3/)).toBeInTheDocument();
    fireEvent.keyDown(first, { key: "Enter" });
    expect(screen.getByText(/順位を上げる/)).toBeInTheDocument();
    fireEvent.keyDown(first, { key: "Escape" });
    fireEvent.blur(first);
    expect(screen.queryByText(/順位を上げる/)).toBeNull();
    expect(screen.queryByText(/次 ↑ 3/)).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
});

it("グループ内で前後が同じならまとめ、単独なら巡回先なしと示す", async () => {
    const monitors = [display(1, 0, 0), display(2, 1920, 0), display(3, 0, -1080)];
    const groups = { M1: 1, M2: 1, M3: 2 };
    const config = createConfig({ swap_within_groups: true, monitor_groups: groups });
    vi.mocked(invoke).mockResolvedValue([[1, 2], [2, 1]]);
    render(<MonitorMap monitors={monitors} config={config} onChange={vi.fn()} />);
    fireEvent.focus(await screen.findByRole("button", { name: "モニター 1、前・次 → 2" }));
    expect(screen.getByText("前・次 → 2")).toBeInTheDocument();
    fireEvent.mouseEnter(screen.getByRole("button", { name: "モニター 3、巡回先なし" }));
    expect(screen.getByText("巡回先なし")).toBeInTheDocument();
    fireEvent.focus(screen.getByRole("button", { name: "モニター 2、前・次 ← 1" }));
    expect(screen.getByText("前・次 ← 1")).toBeInTheDocument();
    expect(screen.queryByText("巡回先なし")).toBeNull();
    expect(invoke).toHaveBeenCalledWith("rotation_routes_cmd", { monitors, order: [], groups });
});
