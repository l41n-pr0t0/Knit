# LibreOffice Impress and Writer for slides.rs: the same JSON lines as DeckCraft's control port, on stdin and
# stdout. Runs with the system's Python, which has LibreOffice's `uno` module.
import base64, json, os, signal, subprocess, sys, tempfile, time
import uno
from com.sun.star.beans import PropertyValue

PIPE = "knit-%d" % os.getuid()


def running():
    """How to reach the LibreOffice that runs: its program, and its profile if it has its own."""
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if os.stat("/proc/" + pid).st_uid != os.getuid():
                continue
            program = os.readlink("/proc/%s/exe" % pid)
            if os.path.basename(program) != "soffice.bin":
                continue
            args = open("/proc/%s/cmdline" % pid, "rb").read().decode().split("\0")
        except OSError:
            continue
        profile = [a for a in args if a.startswith("-env:UserInstallation=")]
        return [os.path.join(os.path.dirname(program), "soffice")] + profile
    return None


def office():
    """The running LibreOffice. It is asked to listen on a pipe only this user can open."""
    local = uno.getComponentContext()
    resolver = local.ServiceManager.createInstanceWithContext("com.sun.star.bridge.UnoUrlResolver", local)
    asked = False
    for _ in range(12):
        try:
            return resolver.resolve("uno:pipe,name=%s;urp;StarOffice.ComponentContext" % PIPE)
        except Exception:
            # Asking while none runs would start one.
            command = running() or sys.exit(0)
            if not asked:
                asked = True
                accept = "--accept=pipe,name=%s;urp;" % PIPE
                subprocess.run(command + [accept], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=8)
            time.sleep(0.25)
    sys.exit(0)


def value(name, v):
    p = PropertyValue()
    p.Name, p.Value = name, v
    return p


def text(page, kind):
    shapes = (page.getByIndex(i) for i in range(page.Count))
    return "\n".join(s.String for s in shapes if s.ShapeType == kind and not s.IsEmptyPresentationObject)


signal.alarm(15)
context = office()
desktop = context.ServiceManager.createInstanceWithContext("com.sun.star.frame.Desktop", context)


def show():
    """The presentation whose slide show runs, and the show."""
    docs = desktop.Components.createEnumeration()
    while docs.hasMoreElements():
        d = docs.nextElement()
        if hasattr(d, "Presentation") and d.Presentation.isRunning() and d.Presentation.Controller:
            return d, d.Presentation.Controller
    return None, None


def writer():
    """A text document, the one in front if there is one, and whether it is."""
    found = None
    docs = desktop.Components.createEnumeration()
    while docs.hasMoreElements():
        d = docs.nextElement()
        if hasattr(d, "supportsService") and d.supportsService("com.sun.star.text.TextDocument") and d.CurrentController:
            if d.CurrentController.Frame.ContainerWindow.isActive():
                return d.CurrentController, True
            found = found or d.CurrentController
    return found, False


def picture(page):
    path = tempfile.mktemp(suffix=".png", dir=os.environ.get("XDG_RUNTIME_DIR"))
    size = (value("PixelWidth", 720), value("PixelHeight", max(1, 720 * page.Height // page.Width)))
    data = uno.Any("[]com.sun.star.beans.PropertyValue", size)
    f = context.ServiceManager.createInstanceWithContext("com.sun.star.drawing.GraphicExportFilter", context)
    f.setSourceDocument(page)
    f.filter((value("URL", uno.systemPathToFileUrl(path)), value("MediaType", "image/png"), value("FilterData", data)))
    with open(path, "rb") as png:
        os.unlink(path)
        return base64.b64encode(png.read()).decode()


typed = ""
for line in sys.stdin:
    # LibreOffice can hang; then this ends, and slides.rs starts it again.
    signal.alarm(5)
    q = json.loads(line)
    method, p = q["method"], q["params"]
    doc, run = show()
    result = {}
    if method == "ui.inspect":
        # None while the show is on its black end page.
        page = run and run.CurrentSlide
        result = {"showing": {"slide": page.Number - 1} if page else None}
        view, front = (None, False) if run else writer()
        if view:
            result.update(page=view.ViewCursor.getPage() - 1, front=front)
    elif not doc and method == "document.inspect":
        view, _ = writer()
        result = {"slides": [{}] * (view.PageCount if view else 0)}
    elif doc and method == "document.inspect":
        pages = [doc.DrawPages.getByIndex(i) for i in range(doc.DrawPages.Count)]
        result = {"slides": [{
            "title": text(s, "com.sun.star.presentation.TitleTextShape"),
            "notes": text(s.NotesPage, "com.sun.star.presentation.NotesShape"),
            "hidden": not s.Visible,
        } for s in pages]}
    elif method == "ui.key":
        if p["key"] == "Enter":
            view = None if doc else writer()[0]
            if doc:
                run.gotoSlide(doc.DrawPages.getByIndex(int(typed) - 1))
            elif view:
                view.ViewCursor.jumpToPage(int(typed))
            typed = ""
        else:
            typed += p["key"]
    elif doc and method == "ui.render":
        result = {"png": picture(doc.DrawPages.getByIndex(p["slide"]))}
    print(json.dumps({"id": q["id"], "ok": True, "result": result}), flush=True)
    signal.alarm(0)
