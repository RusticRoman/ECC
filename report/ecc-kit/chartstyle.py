import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

INK = "#111827"
MUTED = "#4B5563"
GRID = "#E5E7EB"
REF = "#B8C0CC"
NAVY = "#0B1F3A"
BLUE = "#2457D6"
TEAL = "#00A08A"
AMBER = "#C98500"

plt.rcParams.update({
    "font.family": "Helvetica Neue",
    "font.size": 8.5,
    "axes.edgecolor": "#9CA3AF",
    "axes.labelcolor": INK,
    "xtick.color": INK,
    "ytick.color": INK,
    "axes.spines.top": False,
    "axes.spines.right": False,
    "axes.grid": True,
    "grid.color": GRID,
    "grid.linewidth": 0.6,
    "axes.axisbelow": True,
    "savefig.dpi": 220,
    "savefig.bbox": "tight",
    "savefig.pad_inches": 0.04,
})

SERIES = [BLUE, TEAL, AMBER, NAVY, REF]
