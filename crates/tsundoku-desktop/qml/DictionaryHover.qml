import QtQuick

/// Put in a TextEdit, opens `popup` for the word under the pointer.
HoverHandler {
    id: root

    required property TextEdit edit
    required property DictionaryPopup popup

    onPointChanged: {
        if (hovered && popup.moved(point.scenePosition))
            popup.point(edit, characterAt(point.position.x, point.position.y))
    }
    onHoveredChanged: if (!hovered) popup.leave(edit)

    /// The index of the character drawn at a place in the text, or -1.
    function characterAt(x, y) {
        // The nearest gap between characters, so the character is on either side.
        const gap = edit.positionAt(x, y)
        for (const index of [gap, gap - 1]) {
            if (index < 0 || index >= edit.length)
                continue
            const start = edit.positionToRectangle(index)
            const end = edit.positionToRectangle(index + 1)
            // The last of a line has no end on that line; none is wider than it is high.
            const right = end.y === start.y ? end.x : start.x + start.height
            if (x >= start.x && x < right && y >= start.y && y < start.y + start.height)
                return index
        }
        return -1
    }
}
