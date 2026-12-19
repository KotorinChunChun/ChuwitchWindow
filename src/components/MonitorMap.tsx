import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { MonitorInfo, AppConfig } from "../types";

const GROUP_COLORS: Record<number, { fill: string, stroke: string }> = {
    1: { fill: "fill-red-900/40", stroke: "stroke-red-500" },
    2: { fill: "fill-orange-900/40", stroke: "stroke-orange-500" },
    3: { fill: "fill-green-900/40", stroke: "stroke-green-500" },
    4: { fill: "fill-purple-900/40", stroke: "stroke-purple-500" },
    5: { fill: "fill-pink-900/40", stroke: "stroke-pink-500" },
};

type Route = [number, number];

function direction(from: MonitorInfo, to: MonitorInfo) {
    const a = from.monitor_area;
    const b = to.monitor_area;
    const dx = b.left + b.right - a.left - a.right;
    const dy = b.top + b.bottom - a.top - a.bottom;
    return ["→", "↘", "↓", "↙", "←", "↖", "↑", "↗"][(Math.round(Math.atan2(dy, dx) * 4 / Math.PI) + 8) % 8];
}

function rotationHint(source: MonitorInfo, monitors: MonitorInfo[], routes: Route[]) {
    const nextId = routes.find(([from]) => from === source.display_number)?.[1];
    const previousId = routes.find(([, to]) => to === source.display_number)?.[0];
    const next = monitors.find(m => m.display_number === nextId);
    const previous = monitors.find(m => m.display_number === previousId);
    if (!next || !previous) return "巡回先なし";
    const target = (m: MonitorInfo) => `${direction(source, m)} ${m.display_number}`;
    return next === previous
        ? `前・次 ${target(next)}`
        : `前 ${target(previous)}　次 ${target(next)}`;
}

export function MonitorMap({ monitors, config, onChange }: { monitors: MonitorInfo[], config: AppConfig, onChange: (c: AppConfig) => void }) {
    const [selectedMonitor, setSelectedMonitor] = useState<string | null>(null);
    const [hovered, setHovered] = useState<string | null>(null);
    const [focused, setFocused] = useState<string | null>(null);
    const [routes, setRoutes] = useState<Route[] | null>(null);
    const groups = config.swap_within_groups ? config.monitor_groups : null;

    useEffect(() => {
        let active = true;
        setRoutes(null);
        if (monitors.length < 2) return;
        invoke<Route[]>("rotation_routes_cmd", { monitors, order: config.monitor_order, groups })
            .then(result => { if (active) setRoutes(result); })
            .catch(() => { if (active) setRoutes(null); });
        return () => { active = false; };
    }, [monitors, config.monitor_order, groups]);

    // Compute sorted monitors to determine rank
    const orderedMonitors = useMemo(() => {
        return [...monitors].sort((a, b) => {
            const posA = config.monitor_order.indexOf(a.name);
            const posB = config.monitor_order.indexOf(b.name);
            if (posA !== -1 && posB !== -1) return posA - posB;
            if (posA !== -1) return -1;
            if (posB !== -1) return 1;
            return a.monitor_area.left - b.monitor_area.left;
        });
    }, [monitors, config.monitor_order]);

    // Calculate bounding box
    const bbox = useMemo(() => {
        if (monitors.length === 0) return { minX: 0, minY: 0, maxX: 1920, maxY: 1080 };

        let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
        monitors.forEach(m => {
            if (m.monitor_area.left < minX) minX = m.monitor_area.left;
            if (m.monitor_area.top < minY) minY = m.monitor_area.top;
            if (m.monitor_area.right > maxX) maxX = m.monitor_area.right;
            if (m.monitor_area.bottom > maxY) maxY = m.monitor_area.bottom;
        });

        // Add padding (virtual)
        const pX = (maxX - minX) * 0.1;
        const pY = (maxY - minY) * 0.1;

        return {
            minX: minX - pX,
            minY: minY - pY,
            maxX: maxX + pX,
            maxY: maxY + pY
        };
    }, [monitors]);

    const avgH = useMemo(() => {
        if (monitors.length === 0) return 1080;
        return monitors.reduce((sum, m) => sum + (m.monitor_area.bottom - m.monitor_area.top), 0) / monitors.length;
    }, [monitors]);

    const fontTitle = avgH * 0.08;
    const fontSub = avgH * 0.06;
    const fontRes = avgH * 0.05;
    const fontSmall = avgH * 0.04;
    const badgeR = avgH * 0.08;
    const badgeText = avgH * 0.1;
    const strokeW = avgH * 0.01;
    const monitorStrokeW = avgH * 0.02;
    const focusStrokeW = avgH * 0.03;
    const rectRadius = avgH * 0.02;

    const totalW = bbox.maxX - bbox.minX;
    const totalH = bbox.maxY - bbox.minY;

    return (
        <div 
            className="relative flex-1 w-full h-full flex items-center justify-center p-4 min-h-0 overflow-hidden"
            onClick={() => setSelectedMonitor(null)}
        >
            <svg
                viewBox={`${bbox.minX} ${bbox.minY} ${totalW} ${totalH}`}
                className="w-full h-full max-h-full max-w-full"
                preserveAspectRatio="xMidYMid meet"
            >
                {monitors.map(m => {
                    const w = m.monitor_area.right - m.monitor_area.left;
                    const h = m.monitor_area.bottom - m.monitor_area.top;
                    const isPrimary = config.primary_monitor_id ? m.name === config.primary_monitor_id : m.is_primary;
                    const groupId = config.monitor_groups[m.name] || 0;
                    const rank = orderedMonitors.findIndex(om => om.name === m.name) + 1;
                    const hint = routes && rotationHint(m, monitors, routes);
                    const showHint = hint && (hovered ?? focused) === m.name;

                    const handleMonitorClick = (e: React.MouseEvent) => {
                        e.stopPropagation();
                        setSelectedMonitor(m.name);
                    };

                    let fillClass = "fill-slate-800/40";
                    let strokeClass = "stroke-slate-600";
                    let groupBadge = null;

                    if (groupId > 0 && GROUP_COLORS[groupId]) {
                        fillClass = GROUP_COLORS[groupId].fill;
                        strokeClass = GROUP_COLORS[groupId].stroke;
                        // Add a small styled badge for the group number
                        groupBadge = (
                            <g transform={`translate(${m.monitor_area.left + w - badgeR * 1.5}, ${m.monitor_area.top + badgeR * 1.5})`}>
                                <circle r={badgeR} className={fillClass.replace("fill-", "fill-").replace("/40", "") + " " + strokeClass} strokeWidth={strokeW} />
                                <text textAnchor="middle" alignmentBaseline="middle" className="fill-white font-bold" fontSize={badgeText}>G{groupId}</text>
                            </g>
                        );
                    }

                    return (
                        <g key={m.name} role="button" tabIndex={0}
                            aria-label={`モニター ${m.display_number}${hint ? `、${hint}` : ""}`}
                            onMouseEnter={() => setHovered(m.name)} onMouseLeave={() => setHovered(null)}
                            onFocus={() => {
                                setHovered(null);
                                setFocused(m.name);
                            }}
                            onBlur={() => setFocused(null)}
                            onKeyDown={event => {
                                if (event.key === "Enter" || event.key === " ") {
                                    event.preventDefault();
                                    setSelectedMonitor(m.name);
                                }
                                if (event.key === "Escape") setSelectedMonitor(null);
                            }}
                            onClick={handleMonitorClick} className="cursor-pointer hover:opacity-90 transition-opacity">
                            {/* Screen background (内側に枠線を収める) */}
                            <rect
                                x={m.monitor_area.left + monitorStrokeW / 2}
                                y={m.monitor_area.top + monitorStrokeW / 2}
                                width={Math.max(1, w - monitorStrokeW)}
                                height={Math.max(1, h - monitorStrokeW)}
                                rx={Math.max(0, rectRadius - monitorStrokeW / 2)}
                                className={`transition-colors duration-300 ${fillClass} ${strokeClass}`}
                                strokeWidth={monitorStrokeW}
                            />

                            {/* Screen inner glare */}
                            <rect
                                x={m.monitor_area.left + rectRadius}
                                y={m.monitor_area.top + rectRadius}
                                width={Math.max(1, w - rectRadius * 2)}
                                height={h * 0.4}
                                fill="url(#glare)"
                                className="opacity-30 pointer-events-none"
                                rx={rectRadius * 0.5}
                            />

                            {/* Text centered */}
                            <text
                                x={m.monitor_area.left + w / 2}
                                y={m.monitor_area.top + h / 2 - fontTitle * 1.5}
                                textAnchor="middle"
                                alignmentBaseline="middle"
                                className={`font-semibold tracking-wider ${isPrimary ? "fill-blue-400" : "fill-slate-400"} pointer-events-none`}
                                fontSize={fontTitle}
                            >
                                {isPrimary ? `Display ${m.display_number} (Primary)` : `Display ${m.display_number}`}
                            </text>
                            <text
                                x={m.monitor_area.left + w / 2}
                                y={m.monitor_area.top + h / 2}
                                textAnchor="middle"
                                alignmentBaseline="middle"
                                className="fill-slate-300 font-medium pointer-events-none"
                                fontSize={fontSub}
                            >
                                {m.manufacturer}
                            </text>
                            <text
                                x={m.monitor_area.left + w / 2}
                                y={m.monitor_area.top + h / 2 + fontSmall * 2.5}
                                textAnchor="middle"
                                alignmentBaseline="middle"
                                className="fill-slate-400 font-mono pointer-events-none"
                                fontSize={fontSmall}
                            >
                                {m.serial_number}
                            </text>
                            <text
                                x={m.monitor_area.left + w / 2}
                                y={m.monitor_area.top + h / 2 + fontRes * 4}
                                textAnchor="middle"
                                alignmentBaseline="middle"
                                className={showHint ? "fill-white font-bold pointer-events-none" : "fill-slate-500 font-mono pointer-events-none"}
                                fontSize={showHint ? Math.min(h * 0.08, w / 12, fontSub * 1.3) : fontRes}
                            >
                                {showHint ? hint : `${w}x${h}`}
                            </text>

                            {/* Rank Badge */}
                            <g transform={`translate(${m.monitor_area.left + badgeR * 1.5}, ${m.monitor_area.top + badgeR * 1.5})`}>
                                <circle r={badgeR} className="fill-slate-700 stroke-slate-500" strokeWidth={strokeW} />
                                <text textAnchor="middle" alignmentBaseline="central" className="fill-slate-200 font-bold" fontSize={badgeText}>
                                    {rank}
                                </text>
                            </g>

                            {groupBadge}
                        </g>
                    );
                })}

                {/* Selected focus ring (重ならないようにすべてのモニターを描画した後に最前面に描画) */}
                {monitors.filter(m => m.name === selectedMonitor).map(m => {
                    const w = m.monitor_area.right - m.monitor_area.left;
                    const h = m.monitor_area.bottom - m.monitor_area.top;
                    return (
                        <rect
                            key={`focus-${m.name}`}
                            x={m.monitor_area.left - focusStrokeW / 2}
                            y={m.monitor_area.top - focusStrokeW / 2}
                            width={Math.max(1, w + focusStrokeW)}
                            height={Math.max(1, h + focusStrokeW)}
                            rx={Math.max(0, rectRadius + focusStrokeW / 2)}
                            className="fill-none stroke-white drop-shadow-md pointer-events-none"
                            strokeWidth={focusStrokeW}
                        />
                    );
                })}

                <defs>
                    <linearGradient id="glare" x1="0" x2="0" y1="0" y2="1">
                        <stop offset="0%" stopColor="white" stopOpacity="0.1" />
                        <stop offset="100%" stopColor="white" stopOpacity="0" />
                    </linearGradient>
                </defs>
            </svg>

            {/* Editing toolbar for selected monitor */}
            {selectedMonitor && (
                <div 
                    className="absolute bottom-4 left-1/2 -translate-x-1/2 bg-slate-800 border border-slate-700 p-4 rounded-xl shadow-xl flex flex-col items-center space-y-3 z-10 w-max"
                    onClick={(e) => e.stopPropagation()}
                >
                    <div className="text-white font-medium flex items-center space-x-2">
                        <span>選択中: {monitors.find(m => m.name === selectedMonitor)?.display_number || selectedMonitor}</span>
                        <div className="flex space-x-1 bg-slate-900 rounded p-1">
                            <button
                                onClick={() => {
                                    const currentOrder = orderedMonitors.map(om => om.name);
                                    const idx = currentOrder.indexOf(selectedMonitor);
                                    if (idx > 0) {
                                        const newOrder = [...currentOrder];
                                        [newOrder[idx - 1], newOrder[idx]] = [newOrder[idx], newOrder[idx - 1]];
                                        onChange({ ...config, monitor_order: newOrder });
                                    }
                                }}
                                disabled={orderedMonitors.findIndex(om => om.name === selectedMonitor) <= 0}
                                className="px-2 py-1 bg-slate-700 hover:bg-slate-600 disabled:opacity-50 disabled:cursor-not-allowed rounded text-xs text-white"
                            >
                                ▲ 順位を上げる
                            </button>
                            <button
                                onClick={() => {
                                    const currentOrder = orderedMonitors.map(om => om.name);
                                    const idx = currentOrder.indexOf(selectedMonitor);
                                    if (idx < currentOrder.length - 1) {
                                        const newOrder = [...currentOrder];
                                        [newOrder[idx + 1], newOrder[idx]] = [newOrder[idx], newOrder[idx + 1]];
                                        onChange({ ...config, monitor_order: newOrder });
                                    }
                                }}
                                disabled={orderedMonitors.findIndex(om => om.name === selectedMonitor) >= orderedMonitors.length - 1}
                                className="px-2 py-1 bg-slate-700 hover:bg-slate-600 disabled:opacity-50 disabled:cursor-not-allowed rounded text-xs text-white"
                            >
                                ▼ 順位を下げる
                            </button>
                        </div>
                    </div>
                    <div className="flex space-x-4">
                        <button
                            onClick={() => {
                                onChange({ ...config, primary_monitor_id: selectedMonitor });
                            }}
                            className="bg-blue-600 hover:bg-blue-500 text-white px-4 py-2 rounded-lg text-sm font-medium transition-colors"
                        >
                            プライマリにする
                        </button>
                        <div className="flex bg-slate-900 rounded-lg overflow-hidden border border-slate-700">
                            <button
                                onClick={() => {
                                    const newGroups = { ...config.monitor_groups };
                                    delete newGroups[selectedMonitor];
                                    onChange({ ...config, monitor_groups: newGroups });
                                }}
                                className={`px-3 py-2 text-sm font-medium transition-colors ${!config.monitor_groups[selectedMonitor] ? "bg-slate-600 text-white" : "text-slate-400 hover:bg-slate-800"}`}
                            >
                                グループ無
                            </button>
                            {[1, 2, 3, 4, 5].map(g => (
                                <button
                                    key={g}
                                    onClick={() => {
                                        const newGroups = { ...config.monitor_groups };
                                        newGroups[selectedMonitor] = g;
                                        onChange({ ...config, monitor_groups: newGroups });
                                    }}
                                    className={`px-3 py-2 text-sm font-medium transition-colors ${config.monitor_groups[selectedMonitor] === g ? "bg-slate-600 text-white" : "text-slate-400 hover:bg-slate-800"}`}
                                >
                                    G{g}
                                </button>
                            ))}
                        </div>
                    </div>
                </div>
            )}
        </div>
    );
}
