// SPDX-License-Identifier: AGPL-3.0-or-later

/* The plugin's warnings on Linux (dialog.rs in crates/chronotv-plugin): Qt's
 * message box, so C++, as the other dialogs are (settings-dialog.cpp). On
 * Windows, the warnings are MessageBoxW's, which needs no C++. */

#include "warning-dialog.h"

#include <obs-frontend-api.h>

#include <QMessageBox>
#include <QWidget>

void chronotv_warning_dialog(const char *title, const char *text)
{
	auto *window = static_cast<QWidget *>(obs_frontend_get_main_window());
	auto *box = new QMessageBox(QMessageBox::Warning, QString::fromUtf8(title), QString::fromUtf8(text),
				    QMessageBox::Ok, window);

	// Not modal to the application: whatever asked for it goes on.
	box->setWindowModality(Qt::NonModal);
	box->setAttribute(Qt::WA_DeleteOnClose);
	box->show();
}
