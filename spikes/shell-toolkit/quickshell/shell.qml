// Shell toolkit spike: Paper's top bar in Quickshell (QML), the same bar as ../gtk-bar.
// Run: quickshell -p spikes/shell-toolkit/quickshell/shell.qml   (SKYARCH_DARK=1 for dark)
//
// Left: the wordmark and workspaces 1–5 (the focused one underlined, live from Quickshell's
// Hyprland module; click to switch). Middle: the agent's status pill; clicking it cycles
// idle → acting → waiting for you. Right: the stop hint, the microphone and the clock.

import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Hyprland
import Quickshell.Wayland

ShellRoot {
    id: root

    readonly property bool dark: Quickshell.env("SKYARCH_DARK") === "1"
    readonly property var paper: dark ? ({
        ground: "#1E1C19", line: "#36322C", ink: "#ECE6DA", muted: "#A89F91", chip: "#26231F",
        needsFill: "#3A2419", needsLine: "#6B3A22", needsDot: "#E8703F", needsText: "#F59A6B",
        acting: "#8DB2E8", mic: "#93BC86"
    }) : ({
        ground: "#FBF9F4", line: "#DDD6CA", ink: "#1D1B18", muted: "#5E5850", chip: "#F4F1EA",
        needsFill: "#FFF1E8", needsLine: "#F1C3A6", needsDot: "#C2410C", needsText: "#9A3412",
        acting: "#1E4E8C", mic: "#3F6B3A"
    })

    // 0 idle, 1 acting, 2 waiting for you.
    property int agentState: 0
    readonly property var states: [
        { words: "Idle", more: "· say “hey sky” or press Super Space" },
        { words: "Acting", more: "· reading the page in Firefox" },
        { words: "Waiting for you", more: "· skyarch wants to send a message" }
    ]

    SystemClock {
        id: clock
        precision: SystemClock.Minutes
    }

    Variants {
        model: Quickshell.screens

        PanelWindow {
            required property var modelData
            screen: modelData
            anchors { top: true; left: true; right: true }
            implicitHeight: 38
            color: root.paper.ground
            WlrLayershell.namespace: "skyarch-bar"

            Rectangle {
                anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
                height: 1
                color: root.paper.line
            }

            // Left: wordmark and workspaces.
            RowLayout {
                anchors { left: parent.left; leftMargin: 14; verticalCenter: parent.verticalCenter }
                spacing: 24

                Text {
                    text: "skyarch"
                    font { family: "Nunito"; pixelSize: 19; weight: Font.DemiBold }
                    color: root.paper.ink
                }

                Row {
                    spacing: 4
                    Repeater {
                        model: 5
                        Item {
                            id: ws
                            required property int index
                            readonly property int number: index + 1
                            readonly property bool active: Hyprland.focusedWorkspace !== null
                                && Hyprland.focusedWorkspace.id === number
                            function go() {
                                Hyprland.dispatch("hl.dsp.focus({ workspace = " + number + " })")
                            }
                            width: 28
                            height: 26
                            Accessible.role: Accessible.Button
                            Accessible.name: "Workspace " + number
                            Accessible.onPressAction: go()

                            Text {
                                anchors.centerIn: parent
                                text: ws.number
                                font { family: "Nunito"; pixelSize: 13; weight: ws.active ? Font.DemiBold : Font.Normal }
                                color: ws.active || hover.containsMouse ? root.paper.ink : root.paper.muted
                            }
                            Rectangle {
                                visible: ws.active
                                anchors.bottom: parent.bottom
                                width: parent.width
                                height: 2
                                color: root.paper.ink
                            }
                            MouseArea {
                                id: hover
                                anchors.fill: parent
                                hoverEnabled: true
                                onClicked: ws.go()
                            }
                        }
                    }
                }
            }

            // Middle: the agent's status.
            Rectangle {
                id: pill
                readonly property bool needs: root.agentState === 2
                function cycle() { root.agentState = (root.agentState + 1) % 3 }
                anchors.centerIn: parent
                height: 26
                width: pillRow.implicitWidth + 24
                radius: height / 2
                color: needs ? root.paper.needsFill : root.paper.chip
                border { width: 1; color: needs ? root.paper.needsLine : root.paper.line }
                Accessible.role: Accessible.Button
                Accessible.name: root.states[root.agentState].words + " " + root.states[root.agentState].more
                Accessible.onPressAction: cycle()

                Row {
                    id: pillRow
                    anchors { verticalCenter: parent.verticalCenter; left: parent.left; leftMargin: 10 }
                    spacing: 10
                    Rectangle {
                        anchors.verticalCenter: parent.verticalCenter
                        width: 9
                        height: 9
                        radius: 4.5
                        color: root.agentState === 2 ? root.paper.needsDot
                            : root.agentState === 1 ? root.paper.acting : root.paper.muted
                    }
                    Text {
                        text: root.states[root.agentState].words
                        font { family: "Nunito"; pixelSize: 13; weight: Font.DemiBold }
                        color: pill.needs ? root.paper.needsText : root.paper.ink
                    }
                    Text {
                        text: root.states[root.agentState].more
                        font { family: "Nunito"; pixelSize: 13 }
                        color: root.paper.muted
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    onClicked: pill.cycle()
                }
            }

            // Right: stop hint, microphone, clock.
            RowLayout {
                anchors { right: parent.right; rightMargin: 14; verticalCenter: parent.verticalCenter }
                spacing: 18

                Text {
                    text: "stop agent · Super Shift Esc"
                    font { family: "Iosevka"; pixelSize: 12 }
                    color: root.paper.muted
                }
                Row {
                    spacing: 6
                    // The microphone, drawn as Paper draws it: a capsule and a stand.
                    Canvas {
                        width: 14
                        height: 14
                        anchors.verticalCenter: parent.verticalCenter
                        onPaint: {
                            const c = getContext("2d")
                            c.reset()
                            c.scale(14 / 24, 14 / 24)
                            c.strokeStyle = root.paper.mic
                            c.lineWidth = 2
                            c.beginPath()
                            c.roundedRect(9, 3, 6, 11, 3, 3)
                            c.moveTo(5, 11)
                            c.arc(12, 11, 7, Math.PI, 0, true)
                            c.moveTo(12, 18)
                            c.lineTo(12, 21)
                            c.stroke()
                        }
                    }
                    Text {
                        text: "on"
                        font { family: "Nunito"; pixelSize: 13 }
                        color: root.paper.muted
                    }
                }
                Text {
                    text: Qt.formatDateTime(clock.date, "ddd d MMM · hh:mm")
                    font { family: "Nunito"; pixelSize: 13; weight: Font.Medium }
                    color: root.paper.ink
                }
            }
        }
    }
}
