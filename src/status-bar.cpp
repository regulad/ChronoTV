// SPDX-License-Identifier: AGPL-3.0-or-later

/* The clock's label in OBS's status bar (AGENTS.md, "The status bar"), the
 * plugin's only C++, since it's Qt's. OBS's frontend API has nothing for the
 * status bar, so the label goes in through Qt's own API on OBS's main window,
 * QMainWindow::statusBar(). OBS's status widget is a permanent widget that
 * stretches, with the FPS last (UI/window-basic-status-bar.cpp and
 * UI/forms/StatusBarWidget.ui, OBS 31.0.0), so a permanent widget added after
 * it lands right after the FPS.
 *
 * The label is a plain QLabel, not a subclass, and nothing is connected to
 * it, so none of the plugin's code runs for it but these functions. */

#include "status-bar.h"

#include <obs-frontend-api.h>

#include <QLabel>
#include <QMainWindow>
#include <QPointer>
#include <QStatusBar>

/* Null once deleted, by the plugin or with OBS's window. */
static QPointer<QLabel> label;

/* The theme's classes OBS's own stats window colors its figures with
 * (OBSBasicStats, UI/window-basic-stats.cpp), so the colors follow the
 * theme: Yami defines them, and its light variants inherit them
 * (UI/data/themes/Yami.obt). It has no blue one, so blue is drawn by the
 * label's own style sheet (level_style()). */
static const char *level_class(enum chronotv_timesync_level level)
{
	switch (level) {
	case CHRONOTV_TIMESYNC_LEVEL_GOOD:
		return "text-success";
	case CHRONOTV_TIMESYNC_LEVEL_FAIR:
		return "text-warning";
	case CHRONOTV_TIMESYNC_LEVEL_BAD:
		return "text-danger";
	case CHRONOTV_TIMESYNC_LEVEL_INFO:
		return "";
	default:
		return "text-muted";
	}
}

/* Blue is the theme's link color: OBS sets the Qt palette from a theme's
 * palette_ variables (OBSApp::SetTheme and PreparePalette,
 * UI/obs-app-theming.cpp), and Yami's
 * Link is its blue2 (--palette_link in UI/data/themes/Yami.obt). */
static const char *level_style(enum chronotv_timesync_level level)
{
	return level == CHRONOTV_TIMESYNC_LEVEL_INFO ? "color: palette(link);" : "";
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

	if (label)
		return true;
	if (!window)
		return false;
	label = new QLabel();
	/* As OBS's own labels there are (StatusBarWidget.ui). */
	label->setSizePolicy(QSizePolicy::Maximum, QSizePolicy::Maximum);
	label->setAlignment(Qt::AlignCenter);
	label->hide();
	window->statusBar()->addPermanentWidget(label);
	return true;
}

void chronotv_status_bar_set(enum chronotv_timesync_level level, const char *text, const char *tooltip)
{
	if (!label)
		return;
	label->setText(QString::fromUtf8(text));
	label->setToolTip(QString::fromUtf8(tooltip));
	set_look(label, level_class(level), level_style(level));
	label->show();
	/* Grows but never shrinks, so the status bar doesn't shift as the digits
	 * change, as OBS keeps its FPS (OBSBasicStatusBar::UpdateCPUUsage). */
	label->setMinimumWidth(qMax(label->minimumWidth(), label->sizeHint().width()));
}

void chronotv_status_bar_destroy(void)
{
	delete label.data();
	label.clear();
}
