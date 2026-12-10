// SPDX-License-Identifier: AGPL-3.0-or-later

/* ChronoTV's settings dialog (AGENTS.md, "The clock slide"), which the
 * Tools menu opens: Qt's, so C++, as the status bar's labels are
 * (status-bar.cpp). OBS's frontend API has no page of OBS's own Settings for
 * a plugin, only the Tools menu (obs_frontend_add_tools_menu_item). The
 * dialog only asks: the plugin's Rust applies what it's given, and keeps it
 * (settings.rs in crates/chronotv-plugin). */

#include "settings-dialog.h"

#include <obs-frontend-api.h>

#include <QDialog>
#include <QDialogButtonBox>
#include <QDoubleSpinBox>
#include <QFormLayout>
#include <QLabel>
#include <QWidget>

bool chronotv_settings_dialog(const char *title, const char *slide_label, const char *slide_help, double min_s,
			      double max_s, double *slide_s)
{
	auto *window = static_cast<QWidget *>(obs_frontend_get_main_window());

	if (!window || !slide_s)
		return false;

	QDialog dialog(window);
	dialog.setWindowTitle(QString::fromUtf8(title));

	auto *form = new QFormLayout(&dialog);
	auto *slide = new QDoubleSpinBox(&dialog);
	/* To the millisecond, as the plugin keeps it. */
	slide->setRange(min_s, max_s);
	slide->setDecimals(3);
	slide->setSingleStep(0.1);
	slide->setSuffix(QStringLiteral(" s"));
	slide->setValue(*slide_s);
	form->addRow(QString::fromUtf8(slide_label), slide);

	auto *help = new QLabel(QString::fromUtf8(slide_help), &dialog);
	help->setWordWrap(true);
	form->addRow(help);

	auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, &dialog);
	QObject::connect(buttons, &QDialogButtonBox::accepted, &dialog, &QDialog::accept);
	QObject::connect(buttons, &QDialogButtonBox::rejected, &dialog, &QDialog::reject);
	form->addRow(buttons);

	if (dialog.exec() != QDialog::Accepted)
		return false;
	*slide_s = slide->value();
	return true;
}
