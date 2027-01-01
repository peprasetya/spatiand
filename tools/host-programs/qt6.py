"""A Qt 6 program with what programs have, for tools/host-programs-e2e.py: qt6.py <log>

What it writes and its keys are as in gtk3.py, beside it.
"""
import sys

from PyQt6.QtCore import QEvent, QMimeData, QPoint, Qt, QTimer
from PyQt6.QtGui import QColor, QDrag, QImage, QPixmap
from PyQt6.QtWidgets import (QApplication, QComboBox, QCompleter, QFileDialog, QHBoxLayout, QLabel, QLineEdit, QMainWindow, QMenu, QMessageBox,
                             QPlainTextEdit, QPushButton, QSizePolicy, QSplitter, QVBoxLayout, QWidget)

LOG = open(sys.argv[1], "a", buffering=1)


def say(*words):
    print(*words, file=LOG)


class Source(QLabel):
    def mousePressEvent(self, event):
        self.at = event.position()

    def mouseMoveEvent(self, event):
        if (event.position() - self.at).manhattanLength() < 8:
            return
        drag, data = QDrag(self), QMimeData()
        data.setText("dragged")
        drag.setMimeData(data)
        block = QPixmap(40, 20)
        block.fill(QColor(200, 0, 120))
        drag.setPixmap(block)
        drag.exec(Qt.DropAction.CopyAction)
        say("the drag ended")


class Target(QLabel):
    def dragEnterEvent(self, event):
        event.acceptProposedAction()

    def dropEvent(self, event):
        say("dropped", event.mimeData().text())
        event.acceptProposedAction()


class Window(QMainWindow):
    def __init__(self):
        super().__init__()
        self.setWindowTitle("Qt6 test")
        self.resize(600, 400)
        self.others = []
        file = self.menuBar().addMenu("File")
        file.addAction("Dialog", self.dialog)
        file.addAction("Chooser", self.chooser)
        file.addAction("Another", self.another)
        more = file.addMenu("More")
        self.row(more, "One")
        self.row(more.addMenu("Two"), "Deep")
        file.addAction("Quit", application.quit)
        long = self.menuBar().addMenu("Long")
        for n in range(24):
            self.row(long, "L%d" % n)
        self.menus = {"file": file, "long": long}

        content = QWidget()
        column, line = QVBoxLayout(content), QHBoxLayout()
        column.addLayout(line)
        self.setCentralWidget(content)
        combo = QComboBox()
        combo.addItems(["choice %d" % n for n in range(30)])
        combo.setCurrentIndex(3)
        combo.currentTextChanged.connect(lambda t: say("combo", t))
        button = QPushButton("Button")
        button.setToolTip("a tooltip of the button")
        button.clicked.connect(lambda: say("button"))
        link = QLabel('<a href="https://example.invalid/">a link</a>')
        link.linkActivated.connect(lambda _: say("link"))
        link.setSizePolicy(QSizePolicy.Policy.Maximum, QSizePolicy.Policy.Preferred)
        for one in (combo, button, link):
            line.addWidget(one)
        entry = QLineEdit()
        entry.textChanged.connect(lambda t: say("entry", repr(t)))
        completer = QCompleter(["complete one", "complete two", "complete three"])
        completer.setCompletionPrefix("comp")
        entry.setCompleter(completer)
        column.addWidget(entry)
        text = QPlainTextEdit("text\n" * 100)
        text.textChanged.connect(lambda: say("text", repr(text.toPlainText()[:60])))
        text.verticalScrollBar().valueChanged.connect(lambda v: say("scrolled", v))
        column.addWidget(text)
        ends = QSplitter()
        column.addWidget(ends)
        source, target = Source("DRAG ME"), Target("DROP HERE")
        target.setAcceptDrops(True)
        target.setContextMenuPolicy(Qt.ContextMenuPolicy.CustomContextMenu)
        target.customContextMenuRequested.connect(lambda at: self.context(target.mapToGlobal(at)))
        ends.addWidget(source)
        ends.addWidget(target)
        self.parts = {"combo": combo, "button": button, "link": link, "entry": entry, "text": text, "drag": source, "drop": target, "split": ends.handle(1)}

    def row(self, menu, label):
        action = menu.addAction(label)
        action.hovered.connect(lambda: say("over", label))
        action.triggered.connect(lambda: say("chose", label))

    def context(self, at):
        menu = QMenu(self)
        for n in range(6):
            self.row(menu, "C%d" % n)
        menu.exec(at)

    def dialog(self):
        say("answered", QMessageBox.question(self, "Really", "Really?", defaultButton=QMessageBox.StandardButton.Yes).name.lower())

    def chooser(self):
        say("file", QFileDialog.getOpenFileName(self, "Open", "/tmp/home")[0] or None)

    def another(self):
        other = QLabel("the second window")
        other.setWindowTitle("Second")
        other.resize(300, 200)
        other.show()
        self.others.append(other)

    def resizeEvent(self, event):
        super().resizeEvent(event)
        # Once its parts are laid out, those of the divider last.
        QTimer.singleShot(0, self.where)

    def where(self):
        self.centralWidget().layout().activate()
        say("content", self.width(), self.height())
        for name, menu in self.menus.items():
            box = self.menuBar().actionGeometry(menu.menuAction())
            say("at", name, box.x(), box.y(), box.width(), box.height())
        for name, part in self.parts.items():
            at = part.mapTo(self, QPoint(0, 0))
            say("at", name, at.x(), at.y(), part.width(), part.height())

    def keyPressEvent(self, event):
        key = event.key()
        if key == Qt.Key.Key_F5:
            application.clipboard().setImage(QImage("/tmp/home/pic.png"))
        elif key == Qt.Key.Key_F6:
            picture = application.clipboard().image()
            say("pasted", *((picture.width(), picture.height()) if not picture.isNull() else ("nothing",)))
        elif key == Qt.Key.Key_F9:
            self.showNormal() if self.isMaximized() else self.showMaximized()
        elif key == Qt.Key.Key_F11:
            self.showNormal() if self.isFullScreen() else self.showFullScreen()

    def changeEvent(self, event):
        if event.type() == QEvent.Type.ActivationChange and self.isActiveWindow():
            say("has the keyboard")


application = QApplication(sys.argv[:1])
window = Window()
window.show()
QTimer.singleShot(0, lambda: say("up", application.platformName()))
application.exec()
say("ended")
