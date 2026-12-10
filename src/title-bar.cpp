// SPDX-License-Identifier: AGPL-3.0-or-later

/* ChronoTV's version in OBS's title bar, after OBS's own, as Parker asked
 * (2026-12-10): "OBS 33.0.3 - ChronoTV 33.2026.12.10 - Profile: ... - Scenes:
 * ...". OBS's frontend API has nothing for the title, so it goes through Qt's
 * own API on OBS's main window, as the status bar's labels do
 * (status-bar.cpp). OBS sets its title again whenever the profile or the
 * scene collection changes (OBSBasic::UpdateTitleBar in OBS 33.0.0's
 * frontend/widgets/OBSBasic.cpp), so a filter on the window's events puts the
 * version back each time the title changes. */

#include "title-bar.h"

#include <obs-frontend-api.h>

#include <QEvent>
#include <QPointer>
#include <QString>
#include <QWidget>

namespace {

class TitleBar : public QObject {
public:
	TitleBar(QWidget *window, const QString &version)
		: QObject(window),
		  window(window),
		  mark(QStringLiteral(" - ChronoTV ") + version)
	{
		window->installEventFilter(this);
		apply();
	}

	~TitleBar() override
	{
		if (window)
			window->removeEventFilter(this);
	}

protected:
	bool eventFilter(QObject *watched, QEvent *event) override
	{
		if (watched == window && event->type() == QEvent::WindowTitleChange)
			apply();
		return false;
	}

private:
	/* After OBS's version, its title's first part, before " - ": or at the
	 * end of a title laid out otherwise. Setting it changes the title again,
	 * which finds the version there already. */
	void apply()
	{
		if (!window || applying)
			return;
		QString title = window->windowTitle();
		if (title.contains(mark))
			return;
		qsizetype at = title.indexOf(QStringLiteral(" - "));
		title = at < 0 ? title + mark : title.left(at) + mark + title.mid(at);
		applying = true;
		window->setWindowTitle(title);
		applying = false;
	}

	QPointer<QWidget> window;
	QString mark;
	bool applying = false;
};

/* The filter, whose parent is OBS's main window: gone with it, if not
 * stopped before. */
QPointer<TitleBar> title_bar;

} // namespace

void chronotv_title_bar_start(const char *version)
{
	auto *window = static_cast<QWidget *>(obs_frontend_get_main_window());

	if (!window || !version || title_bar)
		return;
	title_bar = new TitleBar(window, QString::fromUtf8(version));
}

void chronotv_title_bar_stop(void)
{
	delete title_bar.data();
}
