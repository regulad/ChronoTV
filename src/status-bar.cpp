// SPDX-License-Identifier: AGPL-3.0-or-later

/* The plugin's labels in OBS's status bar (AGENTS.md, "The status bar"), the
 * plugin's only C++, since it's Qt's. OBS's frontend API has nothing for the
 * status bar, so the labels go in through Qt's own API on OBS's main window,
 * QMainWindow::statusBar(). OBS's status widget, a StatusBarWidget, is a
 * permanent widget that stretches, and holds each of its labels in a QFrame
 * of its own, the FPS's last (UI/window-basic-status-bar.cpp and
 * UI/forms/StatusBarWidget.ui, OBS 31.0.0, unchanged in 33.0.3's frontend/).
 * The theme draws those frames with a separator and padding
 * (StatusBarWidget > QFrame, UI/data/themes/Yami.obt), so each label goes in
 * a frame of its own after the FPS's, and the theme draws it as OBS's own.
 *
 * The labels are plain QLabels, not a subclass, and nothing is connected to
 * them, so none of the plugin's code runs for them but these functions. */

#include "status-bar.h"

#include <obs-frontend-api.h>

#include <QBoxLayout>
#include <QFrame>
#include <QLabel>
#include <QMainWindow>
#include <QPointer>
#include <QStatusBar>

/* An item's label. Both are null once deleted, by the plugin or with OBS's
 * window. */
struct status_item {
	QPointer<QLabel> label;
	/* What's in the status bar: the label's frame, or the label itself. */
	QPointer<QWidget> widget;
};

static status_item items[CHRONOTV_STATUS_BAR_ITEMS];

/* OBS's status widget, if it's laid out as OBS 31.0.0 lays it out. */
static QBoxLayout *status_layout(QStatusBar *bar)
{
	for (QWidget *child : bar->findChildren<QWidget *>(Qt::FindDirectChildrenOnly))
		if (child->inherits("StatusBarWidget"))
			return qobject_cast<QBoxLayout *>(child->layout());
	return nullptr;
}

/* The theme's classes OBS's own stats window colors its figures with
 * (OBSBasicStats, UI/window-basic-stats.cpp), so the colors follow the
 * theme: Yami defines them, and its light variants inherit them
 * (UI/data/themes/Yami.obt). It has no blue one, so blue is drawn by the
 * label's own style sheet (level_style()). */
static const char *level_class(enum chronotv_status_bar_level level)
{
	switch (level) {
	case CHRONOTV_STATUS_BAR_GOOD:
		return "text-success";
	case CHRONOTV_STATUS_BAR_FAIR:
		return "text-warning";
	case CHRONOTV_STATUS_BAR_BAD:
		return "text-danger";
	case CHRONOTV_STATUS_BAR_INFO:
	case CHRONOTV_STATUS_BAR_PLAIN:
	case CHRONOTV_STATUS_BAR_EVALUATION:
		return "";
	default:
		return "text-muted";
	}
}

/* Blue is the theme's link color: OBS sets the Qt palette from a theme's
 * palette_ variables (OBSApp::SetTheme and PreparePalette,
 * UI/obs-app-theming.cpp), and Yami's
 * Link is its blue2 (--palette_link in UI/data/themes/Yami.obt).
 *
 * Purple has neither a class nor a palette role, and a theme's variables are
 * OBS's own, which a style sheet set here can't name, so it's Yami's
 * --purple1, #997FDC, which Yami colors the text of a hidden mixer channel
 * with (VolumeControl.volume-hidden .mixer-category, in OBS 33.0.0's
 * frontend/data/themes/Yami.obt), and which its light variants keep. It's
 * bold too, as Parker asked, so that a setting meant for evaluation stands
 * out. */
static const char *level_style(enum chronotv_status_bar_level level)
{
	switch (level) {
	case CHRONOTV_STATUS_BAR_INFO:
		return "color: palette(link);";
	case CHRONOTV_STATUS_BAR_EVALUATION:
		return "color: #997FDC; font-weight: bold;";
	default:
		return "";
	}
}

/* OBS's setClasses() (shared/qt/wrappers/qt-wrappers.cpp), which isn't
 * plugin API, with the widget's own style sheet too: setting the style sheet
 * again makes Qt apply the theme's rules for the new class. */
static void set_look(QWidget *widget, const char *classes, const char *style)
{
	const QString value = QString::fromLatin1(classes);
	const QString qss = QString::fromLatin1(style);

	if (widget->property("class").toString() == value && widget->styleSheet() == qss)
		return;
	widget->setProperty("class", value);
	widget->setStyleSheet("/* */");
	widget->setStyleSheet(qss);
}

bool chronotv_status_bar_create(void)
{
	auto *window = static_cast<QMainWindow *>(obs_frontend_get_main_window());

	if (items[0].widget)
		return true;
	if (!window)
		return false;

	QBoxLayout *status = status_layout(window->statusBar());

	/* In the order they're shown: each is added after the last. */
	for (status_item &item : items) {
		item.label = new QLabel();
		/* As OBS's own labels and their frames there are (StatusBarWidget.ui). */
		item.label->setSizePolicy(QSizePolicy::Maximum, QSizePolicy::Maximum);
		item.label->setAlignment(Qt::AlignCenter);
		if (status) {
			auto *frame = new QFrame();
			auto *layout = new QHBoxLayout(frame);

			frame->setFrameShape(QFrame::NoFrame);
			frame->setLineWidth(0);
			layout->setContentsMargins(0, 0, 0, 0);
			layout->addWidget(item.label);
			item.widget = frame;
			item.widget->hide();
			status->addWidget(frame);
		} else {
			/* A later OBS laid out otherwise: after its status widget. */
			item.widget = item.label.data();
			item.widget->hide();
			window->statusBar()->addPermanentWidget(item.label);
		}
	}
	return true;
}

void chronotv_status_bar_set(enum chronotv_status_bar_item which, enum chronotv_status_bar_level level,
			     const char *text, const char *tooltip)
{
	if (which < 0 || which >= CHRONOTV_STATUS_BAR_ITEMS)
		return;

	status_item &item = items[which];

	if (!item.label || !item.widget)
		return;
	item.label->setText(QString::fromUtf8(text));
	item.label->setToolTip(QString::fromUtf8(tooltip));
	set_look(item.label, level_class(level), level_style(level));
	item.widget->show();
	/* Grows but never shrinks, so the status bar doesn't shift as the digits
	 * change, as OBS keeps its FPS (OBSBasicStatusBar::UpdateCPUUsage). */
	item.label->setMinimumWidth(qMax(item.label->minimumWidth(), item.label->sizeHint().width()));
}

void chronotv_status_bar_hide(enum chronotv_status_bar_item which)
{
	if (which < 0 || which >= CHRONOTV_STATUS_BAR_ITEMS)
		return;

	status_item &item = items[which];

	if (item.widget)
		item.widget->hide();
}

void chronotv_status_bar_destroy(void)
{
	for (status_item &item : items) {
		/* A frame takes its label with it. */
		delete item.widget.data();
		item.widget.clear();
		item.label.clear();
	}
}
